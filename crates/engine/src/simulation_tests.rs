//! The shipped simulations (library components on the shelf `simulations`): each one loads from
//! the library, runs its default entry on the software adapter at a small size, draws and keeps
//! changing, and an example's copy of its files is the library's own. A component on that shelf
//! that makes no picture has a test of what it does instead.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde_json::{Value as Json, json};

use super::{Fixture, warp};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Components on the shelf `simulations` without a picture of their own, so without a row in
/// [`RUNS`].
const WITHOUT_PICTURE: [&str; 1] = ["blob_bodies"];

/// The names of the library's components on the shelf `simulations`.
fn simulations(f: &Fixture) -> Vec<String> {
    let listed = f.call("comp.library", json!({}));
    let mut names: Vec<String> = listed["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|c| c["place"] == "penumbra")
        .filter(|c| c["shelf"].as_str().is_some_and(|s| s == "simulations" || s.starts_with("simulations/")))
        .filter_map(|c| c["name"].as_str().map(str::to_string))
        .collect();
    names.sort();
    names
}

/// The names a component shows: its own params and the exposed ones.
fn shown(f: &Fixture, path: &str) -> Vec<String> {
    let info = f.call("node.info", json!({"path": path}));
    let own = info["instance_params"].as_array().into_iter().flatten();
    let exposed = info["component"]["exposed"].as_array().into_iter().flatten();
    own.chain(exposed).filter_map(|p| p["name"].as_str().map(str::to_string)).collect()
}

/// How the picture test runs one simulation with its default entry: params set before the first
/// cook (a size at which that entry draws within the test's frames, a smaller grain or agent
/// count), and the frames between the two looks.
struct Run {
    name: &'static str,
    params: &'static [(&'static str, i64)],
    /// Frames from the first look to the second.
    between: u32,
    /// A word on the input `mask`, as in the example: the default grows from a mask's edges.
    word: bool,
}

/// Frames from the first picture to the first look.
const SETTLE: u32 = 60;

/// Each shipped simulation with what its default entry needs. Small sizes keep the software
/// adapter fast. Lenia's gliders need room: at 96 x 54 and 192 x 108 they die out often, and
/// the field stays empty for a second or more until new ones are dropped in.
const RUNS: &[Run] = &[
    Run {
        name: "chladni",
        params: &[("width", 96), ("height", 54), ("grains", 4)],
        between: 60,
        word: false,
    },
    Run { name: "growth", params: &[("width", 96), ("height", 54)], between: 120, word: true },
    Run { name: "lenia", params: &[("width", 256), ("height", 144)], between: 60, word: false },
    Run {
        name: "physarum",
        params: &[("width", 96), ("height", 54), ("agents", 4)],
        between: 60,
        word: false,
    },
    Run { name: "reaction_diffusion", params: &[("width", 96), ("height", 54)], between: 60, word: false },
    Run { name: "sand", params: &[("width", 96), ("height", 54)], between: 60, word: false },
    Run { name: "waves", params: &[("width", 96), ("height", 54)], between: 60, word: false },
];

/// The paths of the shader nodes inside simulation `name`, loaded at `/<name>`.
fn shaders_of(name: &str) -> Vec<String> {
    let file = repo().join("library").join(name).join(format!("{name}.comp.ron"));
    let text = std::fs::read_to_string(file).unwrap();
    text.lines()
        .filter(|l| l.contains("(kind: \"tex.shader\""))
        .filter_map(|l| l.trim().strip_prefix('"').and_then(|l| l.split('"').next()).map(str::to_string))
        .collect()
}

/// The mean difference of two pictures of one size, over red, green and blue.
fn change(a: &Path, b: &Path) -> f64 {
    let read = |p: &Path| penumbra_gpu::image::decode_file(p, 4096).unwrap().to_rgba32f();
    let (a, b) = (read(a), read(b));
    assert_eq!(a.len(), b.len());
    let sum: f64 =
        a.iter().zip(&b).map(|(x, y)| (0..3).map(|c| f64::from((x[c] - y[c]).abs())).sum::<f64>()).sum();
    sum / (3.0 * a.len().max(1) as f64)
}

/// Every simulation in the library loads by `comp.load` and runs its default entry, at a size
/// of its own, on the software adapter. It must draw (a bright pixel) and be alive: its picture
/// changes between two looks some seconds apart. A static picture, such as waves' tiled floor
/// with dead water on it, fails.
#[test]
fn every_simulation_in_the_library_draws_its_default_alive() {
    let f = Fixture::new("simulations");
    f.engine.set_shipped_library(Some(repo().join("library")));
    let names = simulations(&f);
    let mut listed: Vec<&str> = RUNS.iter().map(|r| r.name).chain(WITHOUT_PICTURE).collect();
    listed.sort_unstable();
    assert_eq!(names, listed, "every shipped simulation needs a row in RUNS");
    let Some(gpu) = warp() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call("cook.stepping", json!({"on": true}));
    let shots = f._dir.join("shots");
    for run in RUNS {
        let name = run.name;
        let path = format!("/{name}");
        let loaded = f.call("comp.load", json!({"file": name, "path": path}));
        assert!(loaded["copied"].as_array().is_some_and(|c| !c.is_empty()), "{name}: {loaded}");
        let shown = shown(&f, &path);
        let mut params = serde_json::Map::new();
        for (param, value) in run.params {
            assert!(shown.iter().any(|n| n == param), "{name} has no param {param}");
            params.insert((*param).into(), json!(value));
        }
        // The output picture at the simulation's size, where the component has one.
        for (param, value) in [("out_width", "width"), ("out_height", "height")] {
            let size = run.params.iter().find(|(p, _)| *p == value).map(|(_, v)| *v);
            if let (true, Some(size)) = (shown.iter().any(|n| n == param), size) {
                params.insert(param.into(), json!(size));
            }
        }
        f.call("node.set", json!({"path": path, "params": Json::Object(params)}));
        if run.word {
            f.call(
                "node.create",
                json!({"path": "/word", "kind": "tex.text", "params": {"text": "penumbra", "size": 360.0}}),
            );
            f.call("node.connect", json!({"from": "/word", "to": path, "input": "mask"}));
        }
        let family = f.call("node.info", json!({"path": path}))["component"]["presets"][0].clone();
        let out = format!("{path}/out");
        f.call("node.watch", json!({"path": out}));
        // The software adapter compiles each shader in the background for up to seconds, and a
        // stepped frame does not wait for it: the picture can exist while a step shader is still
        // compiling. Step until the picture exists and no shader inside has a compile pending
        // for some frames in a row (one compiled shader can bring the next one into the cook).
        let shaders = shaders_of(name);
        let started = Instant::now();
        let mut quiet = 0;
        while quiet < 5 {
            assert!(started.elapsed() < Duration::from_secs(300), "{name}: not ready after 5 minutes");
            f.call("cook.step", json!({"frames": 1}));
            std::thread::sleep(Duration::from_millis(20));
            let drawn =
                f.call("node.info", json!({"path": out}))["status"]["has_output"].as_bool() == Some(true);
            let pending = shaders.iter().any(|s| {
                // A shader nothing pulls has no job (null) and costs no wait.
                let job = f.call("node.info", json!({"path": s}))["status"]["job"].clone();
                assert_ne!(job["state"], "failed", "{s}: {job}");
                job["state"] == "queued" || job["state"] == "running"
            });
            quiet = if drawn && !pending { quiet + 1 } else { 0 };
        }
        let look = |frames: u32, file: &str| {
            f.call("cook.step", json!({"frames": frames}));
            let file = shots.join(format!("{name}_{file}.png"));
            let shot = f.call("node.snapshot", json!({"path": out, "file": file}));
            assert_eq!(shot["error"], Json::Null, "{name}: {shot}");
            let max = shot["stats"]["max"].as_array().cloned().unwrap_or_default();
            (file, max.iter().take(3).filter_map(Json::as_f64).fold(0.0, f64::max))
        };
        let (first, _) = look(SETTLE, "first");
        let (second, brightest) = look(run.between, "second");
        let changed = change(&first, &second);
        println!("{name} ({}): brightest {brightest:.3}, change {changed:.4}", family["chosen"]);
        assert!(brightest > 0.2, "{name}: nothing drawn with its default {}", family["chosen"]);
        assert!(changed > 0.002, "{name}: the picture stood still with its default {}", family["chosen"]);
        let presets = &f.call("node.info", json!({"path": path}))["component"]["presets"];
        for family in presets.as_array().into_iter().flatten() {
            assert_eq!(family["problems"], json!([]), "{name}: {family}");
        }
        f.call("node.delete", json!({"path": path}));
        if run.word {
            f.call("node.delete", json!({"path": "/word"}));
        }
    }
}

/// A simulation that nothing shows costs nothing: only its clocks go on. A clock cooks in every
/// frame and takes along whatever its params are bound to, so a clock bound to a measurement of
/// the picture would keep the whole simulation running behind a switch.
#[test]
fn a_simulation_nothing_shows_rests() {
    let f = Fixture::new("simulations_rest");
    f.engine.set_shipped_library(Some(repo().join("library")));
    f.call("cook.stepping", json!({"on": true}));
    for name in simulations(&f) {
        let path = format!("/{name}");
        f.call("comp.load", json!({"file": name, "path": path}));
        f.call("cook.step", json!({"frames": 5}));
        let nodes = f.call("node.list", json!({"path": path, "recursive": true}));
        let nodes = nodes["nodes"].as_array().unwrap();
        assert!(nodes.len() > 5, "{name}: {nodes:?}");
        for node in nodes {
            let at = node["path"].as_str().unwrap();
            let cooks = f.call("node.info", json!({"path": at}))["status"]["cooks"].as_u64().unwrap_or(0);
            assert!(cooks == 0 || node["kind"] == "chan.clock", "{at} cooked {cooks} times unseen");
        }
        f.call("node.delete", json!({"path": path}));
    }
}

/// The example `simulations`: each entry of its dropdown shows the simulation of that name.
#[test]
fn the_simulations_example_shows_what_its_dropdown_says() {
    let types = penumbra_ops::builtin_types().unwrap();
    let text = std::fs::read_to_string(repo().join("examples/simulations/project.ron")).unwrap();
    let ops = penumbra_project::diff(
        &penumbra_project::Content::default(),
        &penumbra_project::parse(&text, &types).unwrap(),
    );
    let net = penumbra_graph::Network::new()
        .apply_with(&types, &ops, penumbra_graph::Params::Keep)
        .unwrap()
        .network;
    let node = |path: &str| net.node(net.resolve(&path.parse().unwrap()).unwrap()).unwrap();
    let entries = node("/simulation").params.get("entries").unwrap().as_str().unwrap().to_string();
    let shown: Vec<String> = node("/show")
        .inputs
        .iter()
        .flatten()
        .map(|port| net.path_of(port.node).unwrap().to_string())
        .collect();
    let named: Vec<String> = entries.lines().map(|name| format!("/{name}/out")).collect();
    assert_eq!(shown, named);
    assert_eq!(named.len(), RUNS.len() - 1, "every simulation but chladni, which has its own example");
}

/// An example that carries a simulation's files (`library/<name>/` beside its project, as
/// `comp.load` copies them) carries the library's own: a fix in the library reaches the example.
#[test]
fn an_example_copy_of_a_simulation_is_the_library_one() {
    let f = Fixture::new("simulation_copies");
    let repo = repo();
    f.engine.set_shipped_library(Some(repo.join("library")));
    let names = simulations(&f);
    let mut examples: Vec<PathBuf> =
        std::fs::read_dir(repo.join("examples")).unwrap().flatten().map(|e| e.path()).collect();
    examples.sort();
    let mut compared = 0;
    for name in &names {
        for example in &examples {
            let copy = example.join("library").join(name);
            let Ok(files) = std::fs::read_dir(&copy) else { continue };
            for file in files.flatten() {
                let original = repo.join("library").join(name).join(file.file_name());
                let (a, b) =
                    (std::fs::read(file.path()).unwrap(), std::fs::read(&original).unwrap_or_default());
                assert!(a == b, "{} differs from {}", file.path().display(), original.display());
                compared += 1;
            }
        }
    }
    assert!(compared > 0, "no example carries a simulation");
}

/// The numbers of the table `output` of the node at `path`, without its header.
fn numbers(f: &Fixture, path: &str, output: &str) -> Vec<Vec<f64>> {
    let table = f.call("table.read", json!({"path": path, "output": output}));
    let cells = |row: &Json| -> Vec<f64> {
        row.as_array().unwrap().iter().map(|c| c.as_str().unwrap().parse().unwrap()).collect()
    };
    table["rows"].as_array().unwrap().iter().skip(1).map(cells).collect()
}

/// `blob_bodies` behind a tracker that sees two spots of light: every spot has a body at its place
/// in the room, and keeps that body while the other one leaves and comes back. The box on the
/// floor between them is never flung. A slot without a blob waits above the room.
#[test]
fn blob_bodies_gives_every_blob_a_body_of_its_own() {
    let f = Fixture::new("blob_bodies");
    f.engine.set_shipped_library(Some(repo().join("library")));
    let Some(gpu) = warp() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call("cook.stepping", json!({"on": true}));
    let create = |path: &str, kind: &str, params: Json| {
        f.call("node.create", json!({"path": path, "kind": kind, "params": params}));
    };
    let wire = |from: &str, output: &str, to: &str, input: &str| {
        f.call("node.connect", json!({"from": from, "output": output, "to": to, "input": input}));
    };
    // A square of 0.4 m in the room of 4 x 3 m: 32 pixels of 12.5 mm. The tracker takes every
    // pixel with a trace of the square for a full one, so the edges lie a quarter pixel inside
    // the outer pixels: exactly on a pixel's border, rounding would add rows on one side.
    let side = 31.5 / 240.0;
    for spot in ["/left", "/right"] {
        let params = json!({"width": 320, "height": 240, "size": [side, side]});
        create(spot, "tex.primitive", params);
    }
    let put = |spot: &str, x: f64, y: f64| {
        let center = [x / 4.0 + 0.5, 0.5 - y / 3.0];
        f.call("node.set", json!({"path": spot, "params": {"center": center}}));
    };
    // The left one comes first, so it takes the first slot.
    put("/left", -1.0, 0.5);
    put("/right", 9.0, -0.5);
    create("/both", "tex.composite", json!({"op": "add"}));
    wire("/left", "out", "/both", "in0");
    wire("/right", "out", "/both", "in1");
    create("/tracker", "tex.blob_track", json!({"detect": "bright", "threshold": 0.3}));
    wire("/both", "out", "/tracker", "in");
    f.call("comp.load", json!({"file": "blob_bodies", "path": "/blobs"}));
    wire("/tracker", "chans", "/blobs", "chans");
    create("/start", "table.text", json!({"format": "csv", "text": "tx,tz,sx,sy,sz\n0,0.1,0.2,0.2,0.2"}));
    create("/box", "physics.bodies", json!({"shape": "box"}));
    wire("/start", "out", "/box", "table");
    create("/solver", "physics.rigid_bodies", json!({}));
    wire("/box", "out", "/solver", "bodies0");
    wire("/blobs", "bodies", "/solver", "bodies1");
    f.call("node.watch", json!({"path": "/solver"}));
    f.call("node.watch", json!({"path": "/blobs/table"}));
    let started = Instant::now();
    while f.call("node.info", json!({"path": "/solver"}))["status"]["has_output"].as_bool() != Some(true) {
        assert!(started.elapsed() < Duration::from_secs(120), "the solver waits");
        f.call("cook.step", json!({"frames": 1}));
        std::thread::sleep(Duration::from_millis(20));
    }
    // The bodies of the slots after `frames` frames.
    let bodies = |frames: u32| {
        f.call("cook.step", json!({"frames": frames}));
        let all = numbers(&f, "/solver", "table");
        let flung = all[0][0].abs().max(all[0][1].abs()).max((all[0][2] - 0.1).abs());
        assert!(flung < 0.01, "the box between the spots was moved by {flung} m");
        all[1..].to_vec()
    };
    let stands = |b: &[f64], x: f64, y: f64, size: f64| {
        let off = [b[0] - x, b[1] - y, b[2] - 0.25];
        // Less than a pixel: a row too many on one side (half a pixel) passes, a shift does not.
        let blobs = || numbers(&f, "/tracker", "blobs");
        assert!(off.iter().all(|v| v.abs() < 0.01), "{b:?} is not at {x}, {y}; blobs {:?}", blobs());
        assert!(b[6..9].iter().all(|s| (s - size).abs() < 0.03), "{b:?} is not {size} m wide");
    };
    let waits = |b: &[f64]| assert!(b[2] > 6.0 && b[6..9].iter().all(|s| *s < 0.002), "{b:?} is in the room");
    stands(&bodies(60)[0], -1.0, 0.5, 0.5);
    put("/right", 1.0, -0.5);
    let b = bodies(60);
    assert_eq!(b.len(), 4, "a body per slot: {b:?}");
    stands(&b[0], -1.0, 0.5, 0.5);
    stands(&b[1], 1.0, -0.5, 0.5);
    waits(&b[2]);
    waits(&b[3]);

    // As wide as their blobs, and as tall as set.
    f.call("node.set", json!({"path": "/blobs", "params": {"body_width": 0.0}}));
    stands(&bodies(90)[1], 1.0, -0.5, 0.4);
    f.call("node.set", json!({"path": "/blobs", "params": {"body_height": 1.2}}));
    let b = bodies(2);
    assert!((b[0][8] - 1.2).abs() < 1e-4 && (b[0][6] - 0.4).abs() < 0.03, "{b:?}");
    waits(&b[2]);

    // An oblong, crooked blob has an oblong, crooked box: 0.8 x 0.3 m, turned by 30 degrees.
    let crooked = |rotate: f64| {
        let size = [0.8 / 3.0, 0.3 / 3.0];
        f.call("node.set", json!({"path": "/right", "params": {"size": size, "rotate": rotate}}));
    };
    let lies = |b: &[f64], turned: f64, long: f64, wide: f64| {
        let off = (b[5] - turned + 90.0).rem_euclid(180.0) - 90.0;
        assert!(off.abs() < 2.0, "{b:?} is not turned by {turned}");
        assert!((b[6] - long).abs() < 0.04 && (b[7] - wide).abs() < 0.04, "{b:?} is not {long} x {wide}");
        assert!((b[8] - 1.2).abs() < 1e-4, "{b:?}");
    };
    crooked(30.0);
    lies(&bodies(90)[1], 30.0, 0.8, 0.3);
    // It turns on past upright and keeps its long side.
    for turned in [50.0, 70.0, 90.0, 110.0] {
        crooked(turned);
        lies(&bodies(3)[1], turned, 0.8, 0.3);
    }
    // In a mirrored picture it leans the other way.
    f.call("node.set", json!({"path": "/blobs", "params": {"room_width": -4.0}}));
    lies(&bodies(3)[1], 70.0, 0.8, 0.3);
    f.call("node.set", json!({"path": "/blobs", "params": {"room_width": 4.0}}));
    // Upright squares of the blob's area on request, and for balls always.
    let upright = |b: &[f64]| {
        let side = (0.8f64 * 0.3).sqrt();
        assert!(b[5].abs() < 1e-3 && (b[6] - side).abs() < 0.03 && b[6] == b[7], "{b:?}");
    };
    f.call("node.set", json!({"path": "/blobs", "params": {"turned": false}}));
    upright(&bodies(3)[1]);
    f.call("node.set", json!({"path": "/blobs", "params": {"turned": true, "shape": "sphere"}}));
    upright(&bodies(3)[1]);
    f.call("node.set", json!({"path": "/blobs", "params": {"shape": "box"}}));
    f.call("node.set", json!({"path": "/right", "params": {"size": [side, side], "rotate": 0.0}}));
    f.call("node.set", json!({"path": "/blobs", "params": {"body_width": 0.5, "body_height": 0.0}}));
    bodies(60);

    // The first blob leaves: at no frame does the body of the second go elsewhere.
    put("/left", -9.0, 0.5);
    for _ in 0..30 {
        let b = bodies(1);
        waits(&b[0]);
        assert!((b[1][0] - 1.0).abs() < 0.01, "{b:?}");
    }
    // It comes back: its body is at its place at once and grows there.
    put("/left", -1.0, 0.5);
    let b = bodies(1);
    assert!((b[0][0] + 1.0).abs() < 0.01 && b[0][6] < 0.2, "{b:?}");
    stands(&bodies(60)[0], -1.0, 0.5, 0.5);

    // Fewer slots, none, and no picture at all: no node inside fails.
    for slots in [1, 0, 4] {
        f.call("node.set", json!({"path": "/tracker", "params": {"slots": slots}}));
        assert_eq!(bodies(2).len(), slots as usize);
    }
    f.call("node.disconnect", json!({"to": "/tracker", "input": "in"}));
    bodies(5);
    let info = f.call("node.info", json!({"path": "/blobs"}));
    assert!(info["errors_inside"].as_array().is_none_or(Vec::is_empty), "{info}");
}
