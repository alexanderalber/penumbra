//! `scan.capture` and `scan.align` against a simulated camera: two synthetic 40 x 24 projectors
//! light overlapping parts of a 96 x 64 camera picture at two camera pixels per projector pixel;
//! the camera thread of the test renders what the published output frame shows them (stripes,
//! flat black) a little late, as a real camera sees the light.

use std::collections::VecDeque;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use penumbra_calib::scan::{Coding, Pattern, Patterns};
use penumbra_camera::{CameraFrame, Key, Matrix, PixelFormat};
use penumbra_core::NodeId;
use penumbra_gpu::projection::Stripes;
use serde_json::json;

use super::Fixture;
use crate::Engine;

const W: usize = 96;
const H: usize = 64;
const PW: u32 = 40;
const PH: u32 = 24;
/// Where each projector's pixel 0, 0 lands in the camera.
const OFFSETS: [(usize, usize); 2] = [(6, 4), (14, 8)];
/// How late the camera sees a change.
const LATENCY: Duration = Duration::from_millis(30);

/// A full-range BT.709 4:2:0 grey frame.
fn frame(luma: Vec<u8>) -> CameraFrame {
    let chroma = W.div_ceil(2) * H.div_ceil(2);
    CameraFrame {
        width: W as u32,
        height: H as u32,
        format: PixelFormat::I420,
        y: luma,
        cb: vec![128; chroma],
        cr: vec![128; chroma],
        shift: (1, 1),
        matrix: Matrix::Bt709,
        full_range: true,
        sequence: 0,
        arrived: Instant::now(),
        delay_ms: None,
    }
}

/// What the camera sees of the projectors showing `stripes` (and nothing else).
/// `fine`: a projector pixel is half a camera pixel (each camera pixel averages 2 x 2), so the
/// finest stripes of each axis are a flat grey to the camera. Also returns where a camera pixel
/// sees lit and dark projector pixels at once (where a real camera flickers).
/// `glare`: the camera's left 40 columns see the light twice as bright, so a full level clips there.
/// Sines are shown as the projector shows them (bent by the stripes' gamma, which the projector
/// bends back) and seen as light, sRGB-encoded.
fn picture(stripes: &[Option<Stripes>], fine: bool, glare: bool) -> (Vec<u8>, Vec<bool>) {
    let mut luma = vec![40u8; W * H];
    let mut mixed = vec![false; W * H];
    let linear = |c: f32| ((c / 255.0 + 0.055) / 1.055).powf(2.4);
    let code =
        |l: f32| ((1.055 * l.max(0.0).powf(1.0 / 2.4) - 0.055) * 255.0).round().clamp(0.0, 255.0) as u8;
    for (s, (ox, oy)) in stripes.iter().zip(OFFSETS) {
        let Some(s) = s else { continue };
        let coding =
            if s.period > 0 { Coding::GrayPhase { period: s.period, steps: s.steps } } else { Coding::Gray };
        let patterns = Patterns::with_coding(s.size[0], s.size[1], coding).unwrap();
        let Some(pattern) = patterns.get(s.pattern as usize) else { continue };
        if matches!(pattern, Pattern::ColumnPhase { .. } | Pattern::RowPhase { .. }) {
            for (i, v) in luma.iter_mut().enumerate() {
                let (x, y) = (i % W, i / W);
                let (u, w) = (((x.saturating_sub(ox)) / 2) as u32, ((y.saturating_sub(oy)) / 2) as u32);
                if x < ox || y < oy || u >= s.size[0] || w >= s.size[1] {
                    continue;
                }
                let signal = s.level * patterns.light(pattern, u, w).powf(1.0 / s.gamma);
                let light = signal.powf(s.gamma);
                *v = code(linear(f32::from(*v)) + (linear(200.0) - linear(40.0)) * light);
            }
            continue;
        }
        for (i, (v, m)) in luma.iter_mut().zip(mixed.iter_mut()).enumerate() {
            let (x, y) = (i % W, i / W);
            if x < ox || y < oy {
                continue;
            }
            if fine {
                let (u, w) = (((x - ox) * 2) as u32, ((y - oy) * 2) as u32);
                let mut lit = 0;
                for (du, dw) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    let (pu, pw) = (u + du, w + dw);
                    if pu < s.size[0] && pw < s.size[1] && patterns.lit(pattern, pu, pw) {
                        lit += 1;
                    }
                }
                *v = v.saturating_add((40.0 * f64::from(lit) * f64::from(s.level)) as u8);
                *m |= (1..4).contains(&lit);
                // Moire: the grey of stripes too fine differs a little between pattern and
                // inverse, too little to decode, enough to look like a change.
                if (1..4).contains(&lit) && s.pattern % 2 == 1 {
                    *v = v.saturating_add(20);
                }
                continue;
            }
            let (u, w) = (((x - ox) / 2) as u32, ((y - oy) / 2) as u32);
            if u < s.size[0] && w < s.size[1] && patterns.lit(pattern, u, w) {
                let gain = if glare && x < 40 { 320.0 } else { 160.0 };
                *v = v.saturating_add((gain * s.level) as u8);
            }
        }
    }
    (luma, mixed)
}

/// How the simulated camera misbehaves.
#[derive(Clone, Copy, Default)]
struct Flaws {
    /// Instead of [`LATENCY`].
    latency: Option<Duration>,
    /// Up to this much later than the latency, at random per frame.
    jitter: Duration,
    /// Two frames in every four a noise burst over a random half of the camera pixels that see
    /// stripes finer than themselves (the same in both), as such stripes flicker in a real
    /// camera.
    flicker: bool,
    /// Projector pixels half a camera pixel.
    fine: bool,
    /// Between frames.
    interval: Option<Duration>,
    /// See [`picture`].
    glare: bool,
    /// The camera sets its exposure by itself: how fast it gets there.
    exposure: Option<Duration>,
    /// The same for its white balance.
    white_balance: Option<Duration>,
    /// Sends nothing while a projector shows this level.
    silent_at: Option<f32>,
}

/// Feeds the camera `key` every few milliseconds with what the projectors showed [`LATENCY`]
/// ago, until dropped.
struct Camera {
    stop: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Camera {
    fn start(engine: Arc<Engine>, key: Key, projectors: Vec<NodeId>) -> Self {
        Self::with(engine, key, projectors, Flaws::default())
    }

    fn with(engine: Arc<Engine>, key: Key, projectors: Vec<NodeId>, flaws: Flaws) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let s = stop.clone();
        let thread = std::thread::spawn(move || {
            let mut history: VecDeque<(Instant, Vec<Option<Stripes>>)> = VecDeque::new();
            let mut seed = 0x2545_f491_4f6c_dd1du64;
            let mut random = move || {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                (seed >> 11) as f64 / (1u64 << 53) as f64
            };
            let mut count = 0u64;
            let mut burst: Vec<bool> = Vec::new();
            let (mut gain, mut tint) = (1.0f64, 0.0f64);
            let mut before = Instant::now();
            while !s.load(Ordering::Relaxed) {
                let now = Instant::now();
                // What the outputs draw: the frame the cook thread published last.
                let out = engine.output();
                let shown: Vec<Option<Stripes>> = projectors
                    .iter()
                    .map(|id| {
                        let p = out.projectors.iter().find(|p| p.node == *id)?;
                        // Without an override a projector shows its content: all lit here.
                        let content = Stripes::gray(0, 1.0, [PW, PH]);
                        if p.flat.is_some() { None } else { Some(p.stripes.unwrap_or(content)) }
                    })
                    .collect();
                if flaws.silent_at.is_some_and(|l| shown.iter().flatten().any(|s| s.level == l)) {
                    std::thread::sleep(Duration::from_millis(4));
                    continue;
                }
                history.push_back((now, shown));
                let latency = flaws.latency.unwrap_or(LATENCY);
                let keep = latency + flaws.jitter + Duration::from_millis(50);
                while history.len() > 1 && history.front().is_some_and(|(t, _)| now.duration_since(*t) > keep)
                {
                    history.pop_front();
                }
                let delay = latency + flaws.jitter.mul_f64(random());
                let seen = history
                    .iter()
                    .rev()
                    .find(|(t, _)| now.duration_since(*t) >= delay)
                    .or(history.front())
                    .map(|(_, s)| s.clone())
                    .unwrap_or_default();
                let (mut luma, mixed) = picture(&seen, flaws.fine, flaws.glare);
                count += 1;
                if flaws.flicker && count % 4 == 2 {
                    burst = (0..W * H).map(|_| random() < 0.5).collect();
                }
                if flaws.flicker && count % 4 >= 2 {
                    for ((v, b), m) in luma.iter_mut().zip(&burst).zip(&mixed) {
                        if *b && *m {
                            *v = if *v > 128 { *v - 40 } else { *v + 40 };
                        }
                    }
                }
                let step = now.duration_since(std::mem::replace(&mut before, now)).as_secs_f64();
                let towards = |speed: Duration| 1.0 - (-step / speed.as_secs_f64()).exp();
                let mean = luma.iter().map(|v| f64::from(*v)).sum::<f64>() / (W * H) as f64;
                if let Some(speed) = flaws.exposure {
                    gain += (130.0 / mean.max(1.0) - gain) * towards(speed);
                    for v in &mut luma {
                        *v = (f64::from(*v) * gain).clamp(0.0, 255.0) as u8;
                    }
                }
                let mut f = frame(luma);
                if let Some(speed) = flaws.white_balance {
                    let goal = if mean > 60.0 { 14.0 } else { 0.0 };
                    tint += (goal - tint) * towards(speed);
                    f.cr.fill(128 + tint as u8);
                }
                engine.camera().feed(&key, f);
                std::thread::sleep(flaws.interval.unwrap_or(Duration::from_millis(4)));
            }
        });
        Self { stop, thread: Some(thread) }
    }
}

impl Drop for Camera {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[test]
fn scan_capture_and_align_with_a_simulated_camera() {
    let f = Fixture::new("scan-capture");
    let key = Key::new("sim", "");
    // The stream exists (fed) before the node wants it, so no real camera is opened.
    f.engine.camera().feed(&key, frame(vec![40; W * H]));
    f.call("node.create", json!({"path": "/cam", "kind": "tex.video_in", "params": {"device": "sim"}}));
    // 40 x 24 pixels of the 1920 x 1080 a projector is without a display.
    let viewport = json!([0.0, 0.0, f64::from(PW) / 1920.0, f64::from(PH) / 1080.0]);
    for p in ["/proj_a", "/proj_b"] {
        f.call("node.create", json!({"path": p, "kind": "out.projector", "params": {"viewport": viewport}}));
    }
    // Dimmed by its colour correction: the scan must not be.
    f.call("node.set", json!({"path": "/proj_b", "params": {"matrix": "0.3 0 0\n0 0.3 0\n0 0 0.3"}}));
    f.call("cook.play", json!({"playing": true}));
    let net = f.engine.session().doc().snapshot();
    let id = |p: &str| net.resolve(&p.parse().unwrap()).unwrap();
    let _camera = Camera::start(f.engine.clone(), key, vec![id("/proj_a"), id("/proj_b")]);

    assert!(f.fail("scan.capture", json!({"camera": "/proj_a"})).contains("not a tex.video_in"));
    assert!(f.fail("scan.capture", json!({"camera": "/cam", "level": 2})).contains("level"));
    assert!(
        f.fail("scan.capture", json!({"camera": "/cam", "projectors": ["/cam"]}))
            .contains("not an out.projector")
    );

    // Left by a blend of an earlier scan: they do not fit the new maps.
    let old = f.engine.session().dir().join("scan/proj_b");
    std::fs::create_dir_all(&old).unwrap();
    let blended = ["proj_to_cam_smooth.exr", "weight.png", "detail.png"];
    for file in blended {
        std::fs::write(old.join(file), "old").unwrap();
    }
    let r = f.call(
        "scan.capture",
        json!({"camera": "/cam", "projectors": ["/proj_a", "/proj_b"], "frames": true, "settle": 0.0}),
    );
    assert_eq!(r["scans"], json!(["scan/proj_a", "scan/proj_b"]), "{r}");
    for file in blended {
        assert!(!old.join(file).exists(), "{file} is from the scan before");
    }
    // Gray code plus sines unless asked otherwise.
    let pictures = Patterns::with_coding(PW, PH, Coding::gray_phase()).unwrap().count();
    for p in r["projectors"].as_array().unwrap() {
        assert_eq!(p["projector"], json!([PW, PH]), "{r}");
        assert_eq!(p["camera"], json!([W, H]), "{r}");
        assert_eq!(p["pictures"], pictures, "{r}");
        // 80 x 48 camera pixels see each projector.
        let valid = p["camera_pixels"]["valid"].as_u64().unwrap();
        assert!((3700..=3840).contains(&valid), "{valid}: {r}");
        assert!(p["projector_pixels"]["measured"].as_u64().unwrap() >= u64::from(PW * PH) * 95 / 100, "{r}");
        assert!(
            p["latency_ms"]["rise"].as_f64().is_some() && p["latency_ms"]["fall"].as_f64().is_some(),
            "{r}"
        );
        assert!(p["margins"]["columns"][0].as_f64().unwrap() > 0.9, "{r}");
        assert!(p["warnings"].as_array().unwrap().is_empty(), "{r}");
    }
    assert!(f.engine.board().state().stripes.is_empty() && f.engine.board().state().flat.is_empty());
    let dir = f.engine.session().dir().to_path_buf();
    for file in ["cam_to_proj.exr", "proj_to_cam.exr", "scene.png", "quality.png", "coding.json"] {
        assert!(dir.join("scan/proj_b").join(file).exists(), "{file}");
    }
    // The frames kept decode alike: their folder records the coding, gamma and projector size.
    let record: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("scan/proj_a/frames/coding.json")).unwrap())
            .unwrap();
    assert_eq!(
        record,
        json!({"coding": "gray_phase", "period": 16, "steps": 8, "gamma": 2.2, "projector": [PW, PH]})
    );
    let frames = std::fs::read_dir(dir.join("scan/proj_a/frames")).unwrap().count();
    assert_eq!(frames, pictures + 1);
    let d = f.call("scan.decode", json!({"frames": "scan/proj_a/frames"}));
    assert_eq!(d["coding_from"], "recorded", "{d}");
    assert_eq!((&d["coding"], &d["projector"]), (&json!("gray_phase"), &json!([PW, PH])), "{d}");
    assert_eq!(d["camera_pixels"]["valid"], r["projectors"][0]["camera_pixels"]["valid"], "{d}");
    // Without the record the number of pictures tells the coding.
    std::fs::remove_file(dir.join("scan/proj_a/frames/coding.json")).unwrap();
    std::fs::remove_file(dir.join("scan/proj_a/coding.json")).unwrap();
    let d = f.call("scan.decode", json!({"frames": "scan/proj_a/frames", "projector": [PW, PH]}));
    assert_eq!((&d["coding_from"], &d["coding"]), (&json!("picture count"), &json!("gray_phase")), "{d}");
    assert_eq!(d["camera_pixels"]["valid"], r["projectors"][0]["camera_pixels"]["valid"], "{d}");

    // A scan of B alone: A, overlapping it, shows black meanwhile instead of its content.
    let r = f.call("scan.capture", json!({"camera": "/cam", "projectors": ["/proj_b"], "out": "alone"}));
    let valid = r["projectors"][0]["camera_pixels"]["valid"].as_u64().unwrap();
    assert!((3700..=3840).contains(&valid), "{valid}: {r}");

    // Alignment: A covers camera x 6..86, y 4..52; B x 14..94, y 8..56. Content: x 6..94, y 8..52.
    for m in ["/map_a", "/map_b"] {
        f.call("node.create", json!({"path": m, "kind": "tex.mapper"}));
    }
    let scans = json!(["scan/proj_a", "scan/proj_b"]);
    let report =
        f.call("scan.align", json!({"scans": scans, "mappers": ["/map_a", "/map_b"], "apply": false}));
    assert_eq!(report["applied"], false);
    let r = f.call("scan.align", json!({"scans": scans, "mappers": ["/map_a", "/map_b"]}));
    assert_eq!(r["applied"], true, "{r}");
    assert_eq!(r["content"]["camera_turned"], "none", "{r}");
    assert!((r["content"]["aspect"].as_f64().unwrap() - 88.0 / 44.0).abs() < 0.05, "{r}");
    let close = |v: &serde_json::Value, want: &[f64]| {
        want.iter().enumerate().all(|(i, w)| (v[i].as_f64().unwrap() - w).abs() < 0.02)
    };
    let params = |path: &str| {
        let info = f.call("node.info", json!({"path": path}));
        let map: serde_json::Map<String, serde_json::Value> = info["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p["name"].as_str().unwrap().to_string(), p["value"].clone()))
            .collect();
        serde_json::Value::Object(map)
    };
    let a = params("/map_a");
    let b = params("/map_b");
    assert!(close(&a["region"], &[0.0, 0.0, 80.0 / 88.0, 1.0]), "{a}");
    assert!(close(&b["region"], &[8.0 / 88.0, 0.0, 80.0 / 88.0, 1.0]), "{b}");
    assert!(close(&a["corner_tl"], &[0.0, 4.0 / 48.0]) && close(&a["corner_tr"], &[0.0, 4.0 / 48.0]), "{a}");
    assert!(close(&a["corner_br"], &[0.0, 0.0]) && close(&a["corner_bl"], &[0.0, 0.0]), "{a}");
    assert!(close(&b["corner_tl"], &[0.0, 0.0]) && close(&b["corner_tr"], &[0.0, 0.0]), "{b}");
    assert!(
        close(&b["corner_br"], &[0.0, -4.0 / 48.0]) && close(&b["corner_bl"], &[0.0, -4.0 / 48.0]),
        "{b}"
    );
    assert_eq!(a["fit"], "stretch");
    assert_eq!(r["projectors"][0]["place"], 0);
    assert!(r["projectors"][0]["error_px"]["median"].as_f64().unwrap() < 1.0, "{r}");

    // Both projectors show parts of one content: where the camera sees its corners follows from
    // the scans and the mappers, and makes the camera's picture the content's.
    let library = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    f.engine.set_shipped_library(Some(library));
    f.call("comp.load", json!({"file": "camera_to_surface", "path": "/flat"}));
    let mappers = json!(["/map_a", "/map_b"]);
    let r = f.call("scan.content_corners", json!({"scans": scans, "mappers": mappers, "node": "/flat"}));
    assert_eq!(r["warnings"], json!([]), "{r}");
    assert!(r["error_px"]["median"].as_f64().unwrap() < 1.0, "{r}");
    let (left, right, top, bottom) = (6.0 / 96.0, 94.0 / 96.0, 8.0 / 64.0, 52.0 / 64.0);
    assert!(close(&r["corners"]["corner_br"], &[right, bottom]), "{r}");
    let flat = f.call("node.info", json!({"path": "/flat"}));
    let corner = |name: &str| {
        let all = flat["instance_params"].as_array().unwrap();
        all.iter().find(|p| p["name"] == name).unwrap()["value"].clone()
    };
    assert!(close(&corner("corner_tl"), &[left, top]) && close(&corner("corner_tr"), &[right, top]));
    assert!(close(&corner("corner_br"), &[right, bottom]) && close(&corner("corner_bl"), &[left, bottom]));
    // One projector's scan is enough, though less exact away from it.
    let r = f.call("scan.content_corners", json!({"scans": ["scan/proj_a"], "mappers": ["/map_a"]}));
    assert!(close(&r["corners"]["corner_bl"], &[left, bottom]), "{r}");
    // Without mappers the content is the projector's own picture.
    let r = f.call("scan.content_corners", json!({"scans": ["scan/proj_b"]}));
    assert!(close(&r["corners"]["corner_tl"], &[14.0 / 96.0, 8.0 / 64.0]), "{r}");
    let e = f.fail("scan.content_corners", json!({"scans": scans, "mappers": mappers, "node": "/cam"}));
    assert!(e.contains("corner_tl"), "{e}");
    f.call("history.undo", json!({}));
    f.call("history.undo", json!({}));

    // One undo step takes it all back.
    f.call("history.undo", json!({}));
    let a = params("/map_a");
    assert!(close(&a["region"], &[0.0, 0.0, 1.0, 1.0]) && close(&a["corner_tl"], &[0.0, 0.0]), "{a}");

    assert!(
        f.fail("scan.align", json!({"scans": scans, "mappers": ["/map_a"]}))
            .contains("one tex.mapper per scan")
    );
    assert!(
        f.fail("scan.align", json!({"scans": scans, "mappers": ["/map_a", "/cam"]}))
            .contains("not a tex.mapper")
    );
    assert!(f.fail("scan.align", json!({"scans": ["nowhere"]})).contains("nowhere"));
    assert!(f.fail("scan.align", json!({"scans": []})).contains("scans"));

    // A projector the camera does not see is named, and the board is cleared after it.
    f.call(
        "node.create",
        json!({"path": "/proj_c", "kind": "out.projector", "params": {"viewport": viewport}}),
    );
    let e = f.fail("scan.capture", json!({"camera": "/cam", "projectors": ["/proj_c"], "timeout": 0.3}));
    assert!(e.contains("/proj_c, white") && e.contains("did not change"), "{e}");
    assert!(f.engine.board().state().stripes.is_empty() && f.engine.board().state().flat.is_empty());
}

#[test]
fn scan_capture_with_sines_places_each_camera_pixel_to_a_fraction_of_a_pixel() {
    let f = Fixture::new("scan-capture-sines");
    let key = Key::new("sim", "");
    f.engine.camera().feed(&key, frame(vec![40; W * H]));
    f.call("node.create", json!({"path": "/cam", "kind": "tex.video_in", "params": {"device": "sim"}}));
    let viewport = json!([0.0, 0.0, f64::from(PW) / 1920.0, f64::from(PH) / 1080.0]);
    f.call(
        "node.create",
        json!({"path": "/proj_a", "kind": "out.projector", "params": {"viewport": viewport}}),
    );
    f.call("cook.play", json!({"playing": true}));
    let net = f.engine.session().doc().snapshot();
    let id = net.resolve(&"/proj_a".parse().unwrap()).unwrap();
    let _camera = Camera::start(f.engine.clone(), key, vec![id]);

    assert!(
        f.fail("scan.capture", json!({"camera": "/cam", "coding": "gray", "gamma": 2.0})).contains("`gamma`")
    );
    let e = f.fail("scan.capture", json!({"camera": "/cam", "coding": "gray_phase", "gamma": 5.0}));
    assert!(e.contains("`gamma` is 1 to 3"), "{e}");
    let r = f.call(
        "scan.capture",
        json!({"camera": "/cam", "coding": "gray_phase", "gamma": 2.0, "settle": 0.0, "frames": true}),
    );
    let p = &r["projectors"][0];
    let patterns = Patterns::with_coding(PW, PH, Coding::gray_phase()).unwrap();
    assert_eq!(p["pictures"], patterns.count(), "{r}");
    assert_eq!(p["coding"], "gray_phase", "{r}");
    assert!(p["warnings"].as_array().unwrap().is_empty(), "{r}");
    let valid = p["camera_pixels"]["valid"].as_u64().unwrap();
    assert!((3700..=3840).contains(&valid), "{valid}: {r}");
    // Each camera pixel sees one projector pixel's light: the decode lands on its centre.
    let dir = f.engine.session().dir().to_path_buf();
    let map = penumbra_gpu::image::decode_file_raw(&dir.join("scan/proj_a/cam_to_proj.exr"), 8192, 1 << 24)
        .unwrap();
    let (ox, oy) = OFFSETS[0];
    let mut worst = 0.0f32;
    for y in oy + 2..oy + 2 * PH as usize - 2 {
        for x in ox + 2..ox + 2 * PW as usize - 2 {
            let at = map.rgba[y * W + x];
            let want = [((x - ox) / 2) as f32 + 0.5, ((y - oy) / 2) as f32 + 0.5];
            worst = worst.max((at[0] * PW as f32 - want[0]).abs()).max((at[1] * PH as f32 - want[1]).abs());
        }
    }
    assert!(worst < 0.1, "{worst}");
    // The kept frames decode alike with the same coding.
    let d = f.call(
        "scan.decode",
        json!({"frames": "scan/proj_a/frames", "projector": [PW, PH], "coding": "gray_phase"}),
    );
    assert_eq!(d["camera_pixels"]["valid"], p["camera_pixels"]["valid"], "{d}");
}

/// A playing show with `/cam` filming `/proj_a`, by a camera of these `flaws`.
fn one_projector(name: &str, flaws: Flaws) -> (Fixture, NodeId, Camera) {
    let f = Fixture::new(name);
    let key = Key::new("sim", "");
    f.engine.camera().feed(&key, frame(vec![40; W * H]));
    f.call("node.create", json!({"path": "/cam", "kind": "tex.video_in", "params": {"device": "sim"}}));
    let viewport = json!([0.0, 0.0, f64::from(PW) / 1920.0, f64::from(PH) / 1080.0]);
    f.call(
        "node.create",
        json!({"path": "/proj_a", "kind": "out.projector", "params": {"viewport": viewport}}),
    );
    f.call("cook.play", json!({"playing": true}));
    let net = f.engine.session().doc().snapshot();
    let id = net.resolve(&"/proj_a".parse().unwrap()).unwrap();
    let camera = Camera::with(f.engine.clone(), key, vec![id], flaws);
    (f, id, camera)
}

/// The camera check of a capture with a camera of these `flaws`: its report and what it warns of.
/// The scan itself may fail; it must not be refused for the check.
fn camera_check(name: &str, flaws: Flaws) -> (serde_json::Value, Vec<String>) {
    let (f, _, _camera) = one_projector(name, flaws);
    let r = f.call("scan.capture", json!({"camera": "/cam", "settle": 0.0}));
    let warnings = r["warnings"].as_array().unwrap().iter();
    let about = warnings.filter_map(|w| w.as_str()).filter(|w| w.starts_with("camera /cam:"));
    (r["camera_check"].clone(), about.map(str::to_string).collect())
}

#[test]
fn a_scan_warns_of_a_camera_that_corrects_its_pictures_and_goes_on() {
    let ms = |v| Some(Duration::from_millis(v));
    let (check, warnings) = camera_check("scan-check-fixed", Flaws::default());
    assert_eq!((&check["ok"], warnings.len()), (&json!(true), 0), "{check} {warnings:?}");
    assert!(check["half_signal"].as_f64().unwrap() < 0.5, "{check}");
    // Slow and quick exposure, then the white balance.
    for (name, flaws, says) in [
        ("scan-check-slow", Flaws { exposure: ms(400), ..Flaws::default() }, "stood still"),
        ("scan-check-quick", Flaws { exposure: ms(5), ..Flaws::default() }, "half the projector's signal"),
        ("scan-check-white", Flaws { white_balance: ms(300), ..Flaws::default() }, "colours shifted"),
    ] {
        let (check, warnings) = camera_check(name, flaws);
        assert_eq!(check["ok"], false, "{name}: {check}");
        assert!(warnings.len() == 1 && warnings[0].contains(says), "{name}: {check} {warnings:?}");
        assert!(warnings[0].contains("manual"), "{warnings:?}");
    }
}

/// Silent at half the signal, which only the camera check shows.
fn fails_the_check() -> Flaws {
    Flaws { silent_at: Some(0.5), ..Flaws::default() }
}

#[test]
fn a_scan_goes_on_without_a_camera_check_that_failed() {
    let (f, _, _camera) = one_projector("scan-check-fails", fails_the_check());
    let r = f.call("scan.capture", json!({"camera": "/cam", "settle": 0.0, "timeout": 1.0}));
    assert!(r.get("camera_check").is_none(), "{r}");
    let warnings = r["warnings"].as_array().unwrap();
    let about = |w: &serde_json::Value| {
        w.as_str().is_some_and(|w| w.contains("could not be checked") && w.contains("sent no frame"))
    };
    assert_eq!(warnings.iter().filter(|w| about(w)).count(), 1, "{r}");
    let valid = r["projectors"][0]["camera_pixels"]["valid"].as_u64().unwrap();
    assert!((3700..=3840).contains(&valid), "{valid}: {r}");
    assert!(f.engine.board().state().stripes.is_empty());
}

#[test]
fn a_scan_ends_when_it_is_cancelled_or_the_app_closes_during_a_failing_check() {
    use crate::scan_capture::{CANCELLED, CaptureArgs, Watch, capture_watched};
    for (name, closes, says) in
        [("scan-check-cancel", false, CANCELLED), ("scan-check-close", true, "the app is closing")]
    {
        let (f, id, _camera) = one_projector(name, fails_the_check());
        let a: CaptureArgs = serde_json::from_value(json!({"camera": "/cam", "timeout": 1.0})).unwrap();
        let cancel = AtomicBool::new(false);
        let (e, dark) = std::thread::scope(|s| {
            let scan = s.spawn(|| {
                let watch = Watch { cancel: &cancel, progress: &|_, _| {} };
                capture_watched(&f.engine, &a, Some(&watch))
            });
            // Until the camera falls silent.
            let half = || f.engine.board().state().stripes.get(&id).is_some_and(|s| s.level == 0.5);
            while !half() && !scan.is_finished() {
                std::thread::sleep(Duration::from_millis(1));
            }
            let dark = half();
            if closes {
                f.engine.shutdown();
            } else {
                cancel.store(true, Ordering::Relaxed);
            }
            (scan.join().unwrap().unwrap_err().0, dark)
        });
        assert!(dark, "{name}: the check did not get to half the signal: {e}");
        assert_eq!(e, says);
    }
}

#[test]
fn scan_align_with_a_camera_turned_a_quarter() {
    let f = Fixture::new("scan-align-turned");
    // The two projectors of the test above, seen by a camera on its side: camera pixel (x, y) of
    // the 64 x 96 picture is (y, 63 - x) of the upright one.
    let dir = f.engine.session().dir().to_path_buf();
    for (k, (ox, oy)) in OFFSETS.iter().enumerate() {
        let mut cam = Vec::new();
        for y in 0..W {
            for x in 0..H {
                let (ux, uy) = (y, H - 1 - x);
                let inside =
                    ux >= *ox && uy >= *oy && (ux - ox) / 2 < PW as usize && (uy - oy) / 2 < PH as usize;
                cam.push(if inside {
                    let u = (((ux - ox) / 2) as f32 + 0.5) / PW as f32;
                    let v = (((uy - oy) / 2) as f32 + 0.5) / PH as f32;
                    [u, v, 1.0, 1.0]
                } else {
                    [-1.0, -1.0, 0.0, 1.0]
                });
            }
        }
        let folder = dir.join(format!("turned/{k}"));
        std::fs::create_dir_all(&folder).unwrap();
        let exr = penumbra_gpu::image::encode_exr_rgba32f(H as u32, W as u32, &cam).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr).unwrap();
        let proj = vec![[0.0f32, 0.0, 1.0, 1.0]; (PW * PH) as usize];
        let exr = penumbra_gpu::image::encode_exr_rgba32f(PW, PH, &proj).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr).unwrap();
    }
    let r = f.call("scan.align", json!({"scans": ["turned/0", "turned/1"]}));
    assert_eq!(r["applied"], false, "{r}");
    assert_ne!(r["content"]["camera_turned"], "none", "{r}");
    let close = |v: &serde_json::Value, want: &[f64]| {
        want.iter().enumerate().all(|(i, w)| (v[i].as_f64().unwrap() - w).abs() < 0.02)
    };
    let (a, b) = (&r["projectors"][0], &r["projectors"][1]);
    assert!(close(&a["region"], &[0.0, 0.0, 80.0 / 88.0, 1.0]), "{r}");
    assert!(close(&b["region"], &[8.0 / 88.0, 0.0, 80.0 / 88.0, 1.0]), "{r}");
    assert!(close(&a["corners"]["corner_tl"], &[0.0, 4.0 / 48.0]), "{r}");
    assert!(close(&b["corners"]["corner_bl"], &[0.0, -4.0 / 48.0]), "{r}");
}

#[test]
fn scan_capture_keeps_in_step_through_a_flickering_late_camera() {
    let f = Fixture::new("scan-capture-flicker");
    let key = Key::new("sim", "");
    f.engine.camera().feed(&key, frame(vec![40; W * H]));
    f.call("node.create", json!({"path": "/cam", "kind": "tex.video_in", "params": {"device": "sim"}}));
    // 80 x 48 projector pixels on 40 x 24 camera pixels: the finest stripes are grey.
    let viewport = json!([0.0, 0.0, f64::from(2 * PW) / 1920.0, f64::from(2 * PH) / 1080.0]);
    f.call(
        "node.create",
        json!({"path": "/proj_a", "kind": "out.projector", "params": {"viewport": viewport}}),
    );
    f.call("cook.play", json!({"playing": true}));
    let net = f.engine.session().doc().snapshot();
    let a = net.resolve(&"/proj_a".parse().unwrap()).unwrap();
    // Noise bursts that look like changes, a latency that varies by more than a frame.
    let flaws = Flaws {
        latency: Some(Duration::from_millis(120)),
        jitter: Duration::from_millis(20),
        flicker: true,
        fine: true,
        interval: Some(Duration::from_millis(16)),
        ..Flaws::default()
    };
    let _camera = Camera::with(f.engine.clone(), key, vec![a], flaws);
    // Plain Gray: the simulated camera flickers on stripes only, not on sines.
    let r = f.call("scan.capture", json!({"camera": "/cam", "settle": 0.05, "retries": 6, "coding": "gray"}));
    let p = &r["projectors"][0];
    // Every pair of pattern and inverse in step: one picture of the pattern before would shift
    // all after it, and the codes would no longer fit together.
    for axis in ["columns", "rows"] {
        let margins = p["margins"][axis].as_array().unwrap();
        for (bit, m) in margins.iter().enumerate().take(margins.len() - 1) {
            assert!(m.as_f64().unwrap() > 0.8, "{axis} bit {bit}: {r}");
        }
    }
    let valid = p["camera_pixels"]["valid"].as_u64().unwrap();
    assert!(valid >= 800, "{valid} of 960: {r}");
}

#[test]
fn scan_capture_at_two_levels_decodes_where_the_bright_one_clips() {
    let f = Fixture::new("scan-capture-levels");
    let key = Key::new("sim", "");
    f.engine.camera().feed(&key, frame(vec![40; W * H]));
    f.call("node.create", json!({"path": "/cam", "kind": "tex.video_in", "params": {"device": "sim"}}));
    let viewport = json!([0.0, 0.0, f64::from(PW) / 1920.0, f64::from(PH) / 1080.0]);
    f.call(
        "node.create",
        json!({"path": "/proj_a", "kind": "out.projector", "params": {"viewport": viewport}}),
    );
    f.call("cook.play", json!({"playing": true}));
    let net = f.engine.session().doc().snapshot();
    let a = net.resolve(&"/proj_a".parse().unwrap()).unwrap();
    let _camera = Camera::with(f.engine.clone(), key, vec![a], Flaws { glare: true, ..Flaws::default() });
    let valid = |r: &serde_json::Value| r["projectors"][0]["camera_pixels"]["valid"].as_u64().unwrap();

    // The full level alone clips on the camera's left 34 of A's 80 columns.
    // Plain Gray: the simulated camera has its glare on stripes only, not on sines.
    let bright =
        f.call("scan.capture", json!({"camera": "/cam", "out": "bright", "settle": 0.0, "coding": "gray"}));
    let clipped = bright["projectors"][0]["camera_pixels"]["clipped"].as_u64().unwrap();
    assert!(clipped > 1500, "{bright}");
    assert!(valid(&bright) < 2300, "{bright}");

    let r = f.call(
        "scan.capture",
        json!({"camera": "/cam", "levels": [1.0, 0.4], "frames": true, "settle": 0.0, "coding": "gray"}),
    );
    let p = &r["projectors"][0];
    assert!((3700..=3840).contains(&valid(&r)), "{r}");
    assert!(p["camera_pixels"]["clipped"].as_u64().unwrap() < 50, "{r}");
    let levels = p["levels"].as_array().unwrap();
    assert_eq!(levels.len(), 2, "{r}");
    assert_eq!(levels[1]["level"], 0.4);
    // The dim pass decodes everything, but at the lower margin loses the ties to the bright one.
    assert!(levels[1]["only"].as_u64().unwrap() > 1500, "{r}");
    assert!(levels[0]["taken"].as_u64().unwrap() > 1500, "{r}");
    assert!(levels[1]["margins"]["columns"][0].as_f64().unwrap() > 0.9, "{r}");
    assert!(p["apart_px"]["median"].as_f64().unwrap() < 0.5, "{r}");
    assert!(p["warnings"].as_array().unwrap().is_empty(), "{r}");
    assert!(f.engine.board().state().stripes.is_empty() && f.engine.board().state().flat.is_empty());

    // Both passes' frames are kept and decode alike, merged.
    let d = f.call(
        "scan.decode",
        json!({"frames": ["scan/proj_a/frames", "scan/proj_a/frames_1"], "projector": [PW, PH], "out": "redecoded"}),
    );
    assert_eq!(d["camera_pixels"]["valid"], p["camera_pixels"]["valid"], "{d}");
    assert_eq!(d["levels"][1]["only"], levels[1]["only"], "{d}");
    let one = f.call("scan.decode", json!({"frames": ["scan/proj_a/frames_1"], "projector": [PW, PH]}));
    assert!(one.get("levels").is_none(), "{one}");
    assert!(f.fail("scan.decode", json!({"frames": []})).contains("1 to 4"));
}

#[test]
fn scan_align_with_projectors_one_above_the_other() {
    let f = Fixture::new("scan-align-column");
    // A 64 x 96 camera, one camera pixel per projector pixel: A at (10, 6), B at (14, 26), so they
    // overlap by 4 rows and the column runs from row 6 to 50 between columns 14 and 50.
    let (cw, ch) = (64usize, 96usize);
    let dir = f.engine.session().dir().to_path_buf();
    for (k, (ox, oy)) in [(10usize, 6usize), (14, 26)].into_iter().enumerate() {
        let mut cam = Vec::new();
        for y in 0..ch {
            for x in 0..cw {
                let inside = x >= ox && y >= oy && x - ox < PW as usize && y - oy < PH as usize;
                cam.push(if inside {
                    [((x - ox) as f32 + 0.5) / PW as f32, ((y - oy) as f32 + 0.5) / PH as f32, 1.0, 1.0]
                } else {
                    [-1.0, -1.0, 0.0, 1.0]
                });
            }
        }
        let folder = dir.join(format!("column/{k}"));
        std::fs::create_dir_all(&folder).unwrap();
        let exr = penumbra_gpu::image::encode_exr_rgba32f(cw as u32, ch as u32, &cam).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr).unwrap();
        let proj = vec![[0.0f32, 0.0, 1.0, 1.0]; (PW * PH) as usize];
        let exr = penumbra_gpu::image::encode_exr_rgba32f(PW, PH, &proj).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr).unwrap();
    }
    let r = f.call("scan.align", json!({"scans": ["column/0", "column/1"]}));
    assert_eq!(r["content"]["layout"], "column", "{r}");
    assert_eq!(r["content"]["camera_turned"], "none", "{r}");
    let close = |v: &serde_json::Value, want: &[f64]| {
        want.iter().enumerate().all(|(i, w)| (v[i].as_f64().unwrap() - w).abs() < 0.02)
    };
    let (a, b) = (&r["projectors"][0], &r["projectors"][1]);
    assert!(close(&a["region"], &[0.0, 0.0, 1.0, 24.0 / 44.0]), "{r}");
    assert!(close(&b["region"], &[0.0, 20.0 / 44.0, 1.0, 24.0 / 44.0]), "{r}");
    // A's share starts 4 columns into it, B's ends 4 columns before its right edge.
    assert!(
        close(&a["corners"]["corner_tl"], &[0.1, 0.0]) && close(&a["corners"]["corner_tr"], &[0.0, 0.0]),
        "{r}"
    );
    assert!(
        close(&b["corners"]["corner_tr"], &[-0.1, 0.0]) && close(&b["corners"]["corner_bl"], &[0.0, 0.0]),
        "{r}"
    );
    assert!((r["content"]["aspect"].as_f64().unwrap() - 36.0 / 44.0).abs() < 0.02, "{r}");
}

/// `scan.run`, the scan button of `tex.scan` nodes: both projectors scanned into the nodes'
/// folders, lined up through the mappers the nodes name, blended into the folders; the nodes then
/// hold the maps. A run can be cancelled and only one runs at a time.
#[test]
fn scan_run_from_tex_scan_nodes_with_a_simulated_camera() {
    let f = Fixture::new("scan-run");
    let key = Key::new("sim", "");
    f.engine.camera().feed(&key, frame(vec![40; W * H]));
    f.call("node.create", json!({"path": "/cam", "kind": "tex.video_in", "params": {"device": "sim"}}));
    let viewport = json!([0.0, 0.0, f64::from(PW) / 1920.0, f64::from(PH) / 1080.0]);
    for (p, m, s) in [("/proj_a", "/map_a", "/scan_a"), ("/proj_b", "/map_b", "/scan_b")] {
        f.call("node.create", json!({"path": p, "kind": "out.projector", "params": {"viewport": viewport}}));
        f.call("node.create", json!({"path": m, "kind": "tex.mapper"}));
        f.call(
            "node.create",
            json!({"path": s, "kind": "tex.scan", "params": {"projector": p, "camera": "cam", "mapper": m, "settle": 0.0}}),
        );
    }
    f.call("cook.play", json!({"playing": true}));
    let net = f.engine.session().doc().snapshot();
    let id = |p: &str| net.resolve(&p.parse().unwrap()).unwrap();
    let _camera = Camera::start(f.engine.clone(), key, vec![id("/proj_a"), id("/proj_b")]);

    let status = f.call("scan.status", json!({}));
    assert_eq!(status["running"], false, "{status}");
    assert_eq!(status["nodes"].as_array().unwrap().len(), 2, "{status}");
    assert!(f.fail("scan.run", json!({"nodes": ["/cam"]})).contains("not a tex.scan"));
    f.call("node.create", json!({"path": "/scan_c", "kind": "tex.scan", "params": {"projector": "/proj_a", "camera": "/proj_b"}}));
    assert!(f.fail("scan.run", json!({})).contains("not a tex.video_in"));
    f.call("node.set", json!({"path": "/scan_c", "params": {"camera": "/cam"}}));
    assert!(f.fail("scan.run", json!({})).contains("both scan /proj_a"));
    f.call("node.delete", json!({"path": "/scan_c"}));

    let r = f.call("scan.run", json!({"wait": true}));
    assert_eq!(r["scans"].as_array().unwrap().len(), 2, "{r}");
    assert!(r["scans"][0]["projector_pixels"].as_u64().unwrap() >= u64::from(PW * PH) * 95 / 100, "{r}");
    assert!((r["align"]["aspect"].as_f64().unwrap() - 88.0 / 44.0).abs() < 0.05, "{r}");
    assert!(r["blend"]["camera_pixels"].as_u64().unwrap() > 0, "{r}");
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    let dir = f.engine.session().dir().to_path_buf();
    for p in ["proj_a", "proj_b"] {
        for file in
            ["proj_to_cam.exr", "cam_to_proj.exr", "scene.png", "weight.png", "proj_to_cam_smooth.exr"]
        {
            assert!(dir.join("scan").join(p).join(file).exists(), "{p}/{file}");
        }
    }
    let region = f.call("node.info", json!({"path": "/map_b"}))["params"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "region")
        .unwrap()["value"]
        .clone();
    assert!((region[0].as_f64().unwrap() - 8.0 / 88.0).abs() < 0.02, "{region}");
    assert!(f.engine.board().state().stripes.is_empty() && f.engine.board().state().flat.is_empty());
    let status = f.call("scan.status", json!({}));
    for n in status["nodes"].as_array().unwrap() {
        let st = &n["state"];
        assert_eq!(st["running"], false, "{status}");
        assert_eq!(st["finished"], 1, "{status}");
        assert!(st["step"].as_str().unwrap().starts_with("scanned"), "{status}");
        assert!(st["error"].is_null(), "{status}");
    }

    // The node holds the maps: projector size, the weight between 0 and 1.
    if let Some(gpu) = crate::testing::gpu() {
        f.engine.attach_gpu(gpu).unwrap();
        let mut shot = serde_json::Value::Null;
        super::eventually("the scan node's weight", || {
            let r = f.registry.dispatch("node.snapshot", &json!({"path": "/scan_a", "output": "weight"}));
            shot = r["result"].clone();
            r["ok"] == true
        });
        assert_eq!(
            (shot["width"].as_u64(), shot["height"].as_u64()),
            (Some(u64::from(PW)), Some(u64::from(PH)))
        );
        let mean = shot["stats"]["mean"][0].as_f64().unwrap();
        assert!(mean > 0.4 && mean < 1.0, "{shot}");
        let map = f.call("node.snapshot", json!({"path": "/scan_a", "output": "proj_to_cam"}));
        assert_eq!(map["width"].as_u64(), Some(u64::from(PW)), "{map}");
    }

    // Cancelled: stops soon, the projectors show their pictures again, the nodes say so.
    let r = f.call("scan.run", json!({"nodes": ["/scan_a"]}));
    assert_eq!(r["started"], true, "{r}");
    assert!(f.fail("scan.run", json!({"nodes": ["/scan_b"]})).contains("already running"));
    super::eventually("its first pattern", || {
        let board = f.engine.board().state();
        !board.stripes.is_empty() || !board.flat.is_empty()
    });
    assert_eq!(f.call("scan.cancel", json!({}))["cancelled"], true);
    super::eventually("the scan to stop", || f.call("scan.status", json!({}))["running"] == false);
    let status = f.call("scan.status", json!({}));
    let a = status["nodes"].as_array().unwrap().iter().find(|n| n["path"] == "/scan_a").unwrap();
    assert_eq!(a["state"]["error"], "cancelled", "{status}");
    assert_eq!(a["state"]["finished"], 2, "{status}");
    assert!(f.engine.board().state().stripes.is_empty() && f.engine.board().state().flat.is_empty());
    assert_eq!(f.call("scan.cancel", json!({}))["cancelled"], false);
}
