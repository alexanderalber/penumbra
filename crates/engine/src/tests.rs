//! End-to-end tests of the engine through its command registry, on a project in a temporary
//! directory with the built-in node types.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use penumbra_core::scratch::{ScratchDir, eventually};
use penumbra_graph::Op;
use penumbra_project::{Actor, Content, Session};
use serde_json::{Value as Json, json};

use crate::{Engine, Registry};

struct Fixture {
    engine: Arc<Engine>,
    registry: Registry,
    _dir: ScratchDir,
}

impl Fixture {
    fn new(name: &str) -> Self {
        Self::with_types(name, penumbra_ops::builtin_types().unwrap())
    }

    fn with_types(name: &str, types: penumbra_graph::NodeTypes) -> Self {
        let dir = ScratchDir::unborn(&format!("engine-{name}"));
        let types = Arc::new(types);
        let session = Arc::new(Session::open(dir.path(), types, &Content::default()).unwrap());
        let engine = Engine::start(session).unwrap();
        let registry = crate::engine_registry(&engine);
        Self { engine, registry, _dir: dir }
    }

    fn call(&self, method: &str, params: Json) -> Json {
        let r = self.registry.dispatch(method, &params);
        assert_eq!(r["ok"], true, "{method} {params}: {r}");
        r["result"].clone()
    }

    fn fail(&self, method: &str, params: Json) -> String {
        let r = self.registry.dispatch(method, &params);
        assert_eq!(r["ok"], false, "{method} {params} should fail: {r}");
        r["error"].as_str().unwrap().to_string()
    }

    fn file(&self) -> String {
        std::fs::read_to_string(self.engine.session().file()).unwrap_or_default()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.engine.shutdown();
    }
}

#[test]
fn build_a_network_and_watch_it_cook() {
    let f = Fixture::new("build");
    f.call("node.create", json!({"path": "/lfo", "kind": "chan.lfo", "params": {"rate": 2}}));
    f.call("node.create", json!({"path": "/c", "kind": "chan.constant"}));
    f.call("node.create", json!({"path": "/m", "kind": "chan.math"}));
    f.call("node.connect", json!({"from": "/lfo", "to": "/m", "input": "a"}));
    f.call("node.connect", json!({"from": "/c", "to": "/m", "input": 1}));
    f.call("node.set", json!({"path": "/c", "params": {"value0": 0.5}}));
    f.call("node.set", json!({"path": "/m", "params": {"op": "multiply"}}));

    let info = f.call("node.info", json!({"path": "/m"}));
    assert_eq!(info["inputs"][0]["from"], "/lfo");
    assert_eq!(info["inputs"][1]["from"], "/c");
    assert_eq!(info["params"][0], json!({"name": "op", "value": "multiply", "default": "add"}));
    // A frame in between gives /m a runtime (and so a status), but nothing cooks it unasked.
    assert!(info["status"].is_null() || info["status"]["cooks"] == 0, "nothing asked for /m yet");
    let lfo = f.call("node.info", json!({"path": "/lfo"}));
    assert_eq!(lfo["outputs"][0]["to"][0], json!({"node": "/m", "input": "a"}));

    f.call("node.watch", json!({"path": "/m"}));
    eventually("/m to cook", || {
        let s = f.call("node.info", json!({"path": "/m"}))["status"].clone();
        s["version"].as_u64().unwrap_or(0) > 0 && s["cooks"].as_u64().unwrap_or(0) > 2
    });
    let s = f.call("cook.status", json!({}));
    assert_eq!(s["watched"], json!(["/m"]));
    assert!(s["frame"].as_i64().unwrap() > 0);

    let list = f.call("node.list", json!({}));
    assert_eq!(list["nodes"].as_array().unwrap().len(), 3);
    assert_eq!(list["nodes"][0], json!({"path": "/c", "kind": "chan.constant"}));
    let kinds = f.call("node.kinds", json!({"kind": "chan.lfo"}));
    assert_eq!(kinds["kinds"][0]["params"][0]["name"], "rate");
    assert_eq!(kinds["kinds"][0].get("block"), None, "a common type is in no block");
    let video = f.call("node.kinds", json!({"kind": "tex.video_in"}));
    assert_eq!(video["kinds"][0]["block"], "inputs");
    let scan = f.call("node.kinds", json!({"kind": "tex.scan"}));
    assert_eq!(scan["kinds"][0]["block"], "scan and shapes");
    let help = f.call("node.kinds", json!({"kind": "chan.lfo", "param": "shape"}))["param"].clone();
    assert_eq!(help["type"], "choice");
    assert_eq!(help["default"], "sine");
    assert_eq!(
        help["choices"][0],
        json!({"value": "sine", "doc": help["choices"][0]["doc"], "default": true})
    );
    assert!(!help["doc"].as_str().unwrap_or_default().is_empty());
    let rate = f.call("node.kinds", json!({"kind": "chan.lfo", "param": "rate"}))["param"].clone();
    assert_eq!((rate["unit"].as_str(), rate["bindable"].as_bool()), (Some("Hz"), Some(true)));
    assert!(f.fail("node.kinds", json!({"param": "rate"})).contains("needs `kind`"));
    assert!(f.fail("node.kinds", json!({"kind": "chan.lfo", "param": "nope"})).contains("no param `nope`"));
    let file = f.call("node.kinds", json!({"kind": "geo.file"}));
    assert!(file["kinds"][0]["tags"].as_array().unwrap().contains(&json!("fbx")), "{file}");
    let slope = f.call("node.kinds", json!({"search": "slope"}));
    let found: Vec<(&str, Option<&str>)> = slope["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|k| (k["kind"].as_str().unwrap_or_default(), k["tag"].as_str()))
        .collect();
    assert!(found.contains(&("tex.slope", None)), "by its name: {found:?}");
    assert!(found.contains(&("chan.derivative", Some("slope"))), "by a tag: {found:?}");
    // A TouchDesigner family word narrows the search to the family it stands for.
    let kinds = |text: &str| -> Vec<String> {
        f.call("node.kinds", json!({"search": text}))["kinds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|k| k["kind"].as_str().unwrap_or_default().to_string())
            .collect()
    };
    let top = kinds("noise top");
    assert!(top.contains(&"tex.noise".to_string()), "{top:?}");
    assert!(top.iter().all(|k| k.starts_with("tex.")), "{top:?}");
    assert_eq!(kinds("Noise TOP"), top);
    assert!(kinds("lfo chop").contains(&"chan.lfo".to_string()));
    assert!(kinds("noise").contains(&"chan.noise".to_string()), "without one, every family");
    assert!(kinds("chop to").contains(&"tex.from_chan".to_string()), "a tag holding the word wins");
}

#[test]
fn moves_are_edits_and_undo_takes_them_back() {
    let f = Fixture::new("place");
    f.call("node.create", json!({"path": "/a", "kind": "chan.constant"}));
    f.call("node.create", json!({"path": "/b", "kind": "chan.constant"}));
    let r = f.call("node.place", json!({"nodes": {"/a": [100.4, -20], "/b": [300, 0]}}));
    assert_eq!(r["history"], "new");
    let pos = |p: &str| f.call("node.info", json!({"path": p}))["pos"].clone();
    assert_eq!((pos("/a"), pos("/b")), (json!([100.0, -20.0]), json!([300.0, 0.0])));
    let list = f.call("history.list", json!({}));
    assert_eq!(list["entries"][0]["label"], "move 2 nodes");
    assert_eq!(f.call("history.undo", json!({}))["undone"], "move 2 nodes");
    assert_eq!(pos("/a"), Json::Null);
    f.call("history.redo", json!({}));
    assert_eq!(pos("/a"), json!([100.0, -20.0]));
    // null leaves a node to the editor to place.
    f.call("node.place", json!({"nodes": {"/b": null}}));
    assert_eq!(pos("/b"), Json::Null);
    // Replacing a node keeps its place.
    f.call("node.replace", json!({"path": "/a", "kind": "chan.noise"}));
    assert_eq!(pos("/a"), json!([100.0, -20.0]));
    assert!(f.fail("node.place", json!({"nodes": {"/a": [1, "x"]}})).contains("invalid"));
    assert!(f.fail("node.place", json!({"nodes": {"/a": [1e30, 0]}})).contains("finite"));
    assert!(f.fail("node.place", json!({"nodes": {"/nope": [0, 0]}})).contains("no node"));
    assert!(f.fail("node.place", json!({"nodes": {}})).contains("empty"));
}

#[test]
fn replace_a_node_keeping_what_fits() {
    let f = Fixture::new("replace");
    f.call("node.create", json!({"path": "/lfo", "kind": "chan.lfo", "params": {"rate": 2}}));
    f.call("node.create", json!({"path": "/m", "kind": "chan.math"}));
    f.call("node.connect", json!({"from": "/lfo", "to": "/m", "input": "a"}));
    f.call("node.create", json!({"path": "/n", "kind": "tex.noise"}));
    f.call("node.bind", json!({"param": "/n.speed", "from": "/lfo"}));
    let r = f.call("node.replace", json!({"path": "/lfo", "kind": "chan.noise"}));
    assert_eq!(r["history"], "new");
    let info = f.call("node.info", json!({"path": "/lfo"}));
    assert_eq!(info["kind"], "chan.noise");
    let m = f.call("node.info", json!({"path": "/m"}));
    assert_eq!(m["inputs"][0]["from"], "/lfo");
    let n = f.call("node.info", json!({"path": "/n"}));
    assert!(n.to_string().contains("/lfo"), "the binding stays: {n}");
    // chan.noise has no `rate`.
    assert!(r["lost"].as_array().unwrap().iter().any(|l| l == "param rate"), "{r}");
    f.call("history.undo", json!({}));
    assert_eq!(f.call("node.info", json!({"path": "/lfo"}))["kind"], "chan.lfo");
    assert!(f.fail("node.replace", json!({"path": "/m", "kind": "comp.base"})).contains("component"));
}

#[test]
fn delete_a_node_and_heal_its_wires() {
    let f = Fixture::new("delete-heal");
    for (path, kind) in [("/noise", "tex.noise"), ("/level", "tex.level"), ("/out", "tex.null")] {
        f.call("node.create", json!({"path": path, "kind": kind}));
    }
    f.call("node.connect", json!({"from": "/noise", "to": "/level"}));
    f.call("node.connect", json!({"from": "/level", "to": "/out"}));
    let source = || f.call("node.info", json!({"path": "/out"}))["inputs"][0]["from"].clone();
    let r = f.call("node.delete", json!({"path": "/level", "heal": true}));
    assert_eq!(r["healed"], json!(["/noise to /out:in"]));
    assert_eq!(source(), "/noise");
    // One undo step for the node and the wire.
    assert_eq!(f.call("history.undo", json!({}))["undone"], "delete /level");
    assert_eq!(source(), "/level");
    // Without `heal` the input stays empty.
    let r = f.call("node.delete", json!({"path": "/level"}));
    assert!(r.get("healed").is_none(), "{r}");
    assert_eq!(source(), Json::Null);
}

#[test]
fn a_run_of_inputs_grows_as_wires_come_in() {
    let f = Fixture::new("runs");
    for p in ["/a", "/b", "/c"] {
        f.call("node.create", json!({"path": p, "kind": "chan.lfo"}));
    }
    f.call("node.create", json!({"path": "/m", "kind": "chan.merge"}));
    let names = |info: &Json| -> Vec<String> {
        info["inputs"].as_array().unwrap().iter().map(|i| i["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names(&f.call("node.info", json!({"path": "/m"}))), ["in0", "in1"]);
    // Without an input named, each wire takes the next free slot.
    f.call("node.connect", json!({"from": "/a", "to": "/m"}));
    f.call("node.connect", json!({"from": "/b", "to": "/m"}));
    // The name chan.merge's inputs had before the run still finds it.
    f.call("node.connect", json!({"from": "/c", "to": "/m", "input": "d"}));
    let info = f.call("node.info", json!({"path": "/m"}));
    assert_eq!(names(&info), ["in0", "in1", "in2", "in3", "in4"]);
    let from: Vec<&Json> = info["inputs"].as_array().unwrap().iter().map(|i| &i["from"]).collect();
    assert_eq!(from, [&json!("/a"), &json!("/b"), &Json::Null, &json!("/c"), &Json::Null]);
    assert!(
        f.fail("node.connect", json!({"from": "/a", "to": "/m", "input": "in64"})).contains("in0 .. in63")
    );
    let kinds = f.call("node.kinds", json!({"kind": "chan.merge"}));
    assert_eq!(kinds["kinds"][0]["inputs"].as_array().unwrap().len(), 1, "{kinds}");
}

#[test]
fn errors_say_what_is_wrong() {
    let f = Fixture::new("errors");
    assert!(f.fail("node.create", json!({"path": "/x", "kind": "chan.nope"})).contains("chan.lfo"));
    assert!(f.fail("node.create", json!({"path": "x", "kind": "chan.lfo"})).contains("must start with"));
    assert!(f.fail("node.create", json!({"path": "/x", "kind": "chan.lfo", "colour": 1})).contains("colour"));
    f.call("node.create", json!({"path": "/x", "kind": "chan.lfo"}));
    assert!(f.fail("node.set", json!({"path": "/x", "params": {"rate": "fast"}})).contains("rate"));
    assert!(f.fail("node.connect", json!({"from": "/x", "to": "/x", "input": "q"})).contains("no input"));
    assert!(f.fail("node.info", json!({"path": "/y"})).contains("no node at /y"));
    assert!(f.fail("node.batch", json!({"ops": []})).contains("empty"));
    assert!(f.fail("nope", json!({})).contains("commands"));
    let all = f.call("commands", json!({}));
    assert!(all["commands"].as_array().unwrap().iter().any(|c| c["id"] == "node.batch"));
}

#[test]
fn a_claim_groups_edits_and_blocks_the_user() {
    let f = Fixture::new("claim");
    f.call("edit.begin", json!({"label": "demo"}));
    let s = f.engine.session();
    let op =
        Op::Create { path: "/u".parse().unwrap(), kind: "chan.constant".into(), params: Default::default() };
    assert!(s.edit(Actor::User, &[op], None, "", Instant::now()).is_err());
    f.call("node.create", json!({"path": "/a", "kind": "chan.constant"}));
    let r = f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/b", "kind": "chan.constant"},
            {"op": "set", "param": "/b.value0", "value": 0.25},
        ]}),
    );
    assert_eq!(r["history"], "merged");
    assert_eq!(r["created"], json!(["/b"]));
    let h = f.call("history.list", json!({}));
    assert_eq!(h["total"], 1);
    assert_eq!(f.call("edit.end", json!({}))["was_claimed"], true);
    assert_eq!(f.call("edit.status", json!({}))["mode"], "user");

    f.call("history.undo", json!({}));
    assert_eq!(f.call("node.list", json!({}))["nodes"], json!([]));
    f.call("history.redo", json!({}));
    assert_eq!(f.call("node.list", json!({}))["nodes"].as_array().unwrap().len(), 2);
}

#[test]
fn autosave_and_external_edits_run_on_the_project_thread() {
    let f = Fixture::new("files");
    f.call("node.create", json!({"path": "/a", "kind": "chan.constant", "params": {"value0": 0.75}}));
    eventually("autosave", || {
        f.file().contains(r#""/a": (kind: "chan.constant", params: {"value0": 0.75}),"#)
    });
    let edited = f.file().replace("0.75", "0.5");
    std::fs::write(f.engine.session().file(), edited).unwrap();
    eventually("the merge", || {
        f.call("node.info", json!({"path": "/a"}))["params"][0]["value"] == json!(0.5)
    });
    let h = f.call("history.list", json!({}));
    assert_eq!(h["entries"][0]["source"], "project_file");
    assert_eq!(f.call("project.info", json!({}))["file_error"], Json::Null);
}

#[test]
fn shutdown_writes_what_autosave_has_not_yet() {
    let f = Fixture::new("shutdown");
    f.call("node.create", json!({"path": "/late", "kind": "chan.constant"}));
    f.engine.shutdown();
    assert!(f.file().contains("/late"), "{}", f.file());
    // The cook thread is gone; commands that need it fail instead of hanging.
    assert!(f.fail("cook.status", json!({})).contains("stopped"));
}

#[test]
fn thumbnail_switch() {
    let f = Fixture::new("thumbs");
    assert_eq!(f.call("cook.status", json!({}))["thumbnails"]["mode"], "always");
    f.call("cook.thumbnails", json!({"mode": "when_free"}));
    assert_eq!(f.call("cook.status", json!({}))["thumbnails"]["mode"], "when_free");
    assert!(f.fail("cook.thumbnails", json!({"enabled": false})).contains("mode"));
    assert_eq!(f.call("cook.status", json!({}))["thumbnails"]["min_interval"], 1);
    let r = f.call("cook.thumbnails", json!({"every": 6}));
    assert_eq!((r["mode"].as_str(), r["every"].as_u64()), (Some("when_free"), Some(6)));
    assert_eq!(f.call("cook.status", json!({}))["thumbnails"]["min_interval"], 6);
    for bad in [json!({}), json!({"every": 0}), json!({"every": 61})] {
        assert!(!f.fail("cook.thumbnails", bad).is_empty());
    }
    eventually("the cooker to take the setting", || f.engine.view().thumbnail_every == 6);
    // A project setting: undoable, listed with the others, written to the file.
    let settings = f.call("project.settings", json!({}))["settings"].clone();
    let thumbs = settings.as_array().unwrap().iter().find(|s| s["name"] == "thumbnails").unwrap().clone();
    assert_eq!(thumbs["value"], "when_free");
    assert_eq!(thumbs["choices"], json!(["always", "when_free", "never"]));
    f.call("history.undo", json!({}));
    assert_eq!(f.call("cook.status", json!({}))["thumbnails"]["min_interval"], 1);
    eventually("the cooker to follow the undo", || f.engine.view().thumbnail_every == 1);
    f.call("project.save", json!({}));
    assert!(f.file().contains(r#""thumbnails": "when_free""#), "{}", f.file());
}

#[test]
fn a_lost_gpu_stops_the_passes_records_the_crash_and_saves_no_state() {
    let Some((_turn, gpu)) = crate::testing::own_gpu() else { return };
    let f = Fixture::new("lost");
    let marker = f.engine.session().dir().join("marker").join(crate::crash::FILE);
    f.engine.set_crash_marker(Some(marker.clone()));
    f.engine.attach_gpu(gpu).unwrap();
    f.call("node.create", json!({"path": "/n", "kind": "tex.noise", "params": {"width": 32, "height": 16}}));
    f.call("node.watch", json!({"path": "/n"}));
    eventually("a pass", || f.call("cook.status", json!({}))["pass"].as_u64() > Some(2));
    assert!(f.fail("gpu.simulate_loss", json!({})).contains("confirm"));
    f.call("gpu.simulate_loss", json!({"confirm": true}));
    let m = crate::crash::take(&marker).unwrap();
    assert!(m.reason.starts_with("GPU device lost: simulated"), "{m:?}");
    assert_eq!(std::path::Path::new(&m.project), f.engine.session().dir());
    assert!(f.call("gpu.info", json!({}))["lost"].as_str().is_some());
    // No further passes, and no state written from a lost device.
    let pass = f.call("cook.status", json!({}))["pass"].as_u64();
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(f.call("cook.status", json!({}))["pass"].as_u64(), pass);
    assert!(f.engine.save_state(Duration::from_secs(1)).unwrap_err().0.contains("lost"));
    // The notice goes when the clock runs again.
    f.engine.set_notice(Some("paused".into()));
    assert_eq!(f.call("cook.status", json!({}))["notice"], "paused");
    f.call("cook.play", json!({"playing": true}));
    assert_eq!(f.call("cook.status", json!({}))["notice"], Json::Null);
}

#[test]
fn snapshot_of_a_texture_node() {
    let f = Fixture::new("snapshot");
    assert!(f.fail("node.snapshot", json!({"path": "/n"})).contains("no GPU"));
    assert_eq!(f.call("gpu.info", json!({}))["attached"], false);
    let Some(gpu) = crate::testing::gpu() else { return };
    f.engine.attach_gpu(gpu.clone()).unwrap();
    assert!(f.engine.attach_gpu(gpu).is_err());
    f.call("node.create", json!({"path": "/n", "kind": "tex.noise", "params": {"width": 32, "height": 16}}));
    f.call("node.create", json!({"path": "/l", "kind": "chan.lfo"}));
    let out = f.engine.session().dir().join("shots").join("n.png");
    let r = f.call("node.snapshot", json!({"path": "/n", "file": out}));
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(32), Some(16)));
    let png = std::fs::read(&out).unwrap();
    assert_eq!(png.get(1..4), Some(&b"PNG"[..]));
    let mean = r["stats"]["mean"][0].as_f64().unwrap();
    assert!(mean > 0.1 && mean < 0.9, "{r}");
    // A relative file lands in the project, not where the process was started.
    f.call("node.snapshot", json!({"path": "/n", "file": "shots/relative.png"}));
    assert!(f.engine.session().dir().join("shots").join("relative.png").is_file());
    assert!(f.fail("node.snapshot", json!({"path": "/l"})).contains("not a texture"));
    assert!(f.fail("node.snapshot", json!({"path": "/n", "output": "nope"})).contains("nope"));

    // A shader node's params from its header show up in node.info.
    std::fs::write(
        f.engine.session().dir().join("s.wgsl"),
        "// @param gain float = 0.5\n@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(params.gain); }",
    )
    .unwrap();
    f.call(
        "node.create",
        json!({"path": "/s", "kind": "tex.shader", "params": {"file": "s.wgsl", "resolution": "custom", "width": 4, "height": 4, "typo": 1}}),
    );
    let r = f.call("node.snapshot", json!({"path": "/s"}));
    assert!((r["stats"]["mean"][0].as_f64().unwrap() - 0.5).abs() < 1e-3, "{r}");
    assert!(r["warning"].as_str().unwrap().contains("typo"));
    let info = f.call("node.info", json!({"path": "/s"}));
    assert_eq!(info["instance_params"][0]["name"], "gain");
    assert_eq!(info["instance_params"][1], json!({"name": "typo", "value": 1, "declared": false}));
    // A node waiting for a failed one says which node failed and why.
    std::fs::write(
        f.engine.session().dir().join("bad.wgsl"),
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return nope; }",
    )
    .unwrap();
    f.call(
        "node.create",
        json!({"path": "/bad", "kind": "tex.shader", "params": {"file": "bad.wgsl", "resolution": "custom", "width": 4, "height": 4}}),
    );
    f.call("node.create", json!({"path": "/after", "kind": "tex.shader", "params": {"file": "s.wgsl"}}));
    f.call("node.connect", json!({"from": "/bad", "to": "/after", "input": 0}));
    let e = f.fail("node.snapshot", json!({"path": "/after"}));
    assert!(e.contains("/after has no result: waits for /bad, which failed: "), "{e}");
    assert!(e.contains("bad.wgsl:1"), "{e}");

    // A mapper: the right half of a white input, its top left corner pulled a quarter in.
    f.call(
        "node.create",
        json!({"path": "/c", "kind": "tex.constant", "params": {"color": [1, 1, 1, 1], "width": 64, "height": 36}}),
    );
    f.call(
        "node.create",
        json!({"path": "/m", "kind": "tex.mapper", "params": {"region": [0.5, 0, 0.5, 1], "fit": "stretch", "corner_tl": [0.25, 0.25], "width": 192, "height": 108}}),
    );
    assert!(f.fail("node.snapshot", json!({"path": "/m"})).contains("connect an input"));
    f.call("node.connect", json!({"from": "/c", "to": "/m", "input": 0}));
    let r = f.call("node.snapshot", json!({"path": "/m"}));
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(192), Some(108)), "{r}");
    // The quadrilateral (0.25, 0.25), (1, 0), (1, 1), (0, 1) covers 3/4 of the picture.
    let mean = r["stats"]["mean"][0].as_f64().unwrap();
    assert!((mean - 0.75).abs() < 0.02, "{r}");
    // Its picture is one 192x108 texture; the constant's 64x36 one is in the list too.
    let m = f.call("node.memory", json!({}));
    let mapper =
        m["nodes"].as_array().unwrap().iter().find(|n| n["path"] == "/m").cloned().unwrap_or_default();
    assert_eq!(mapper["bytes"].as_u64().map(|b| b >= 192 * 108 * 8), Some(true), "{m}");
    assert_eq!(f.call("node.info", json!({"path": "/m"}))["status"]["gpu_bytes"], mapper["bytes"], "{m}");
    let total = m["nodes_bytes"].as_u64().unwrap_or(0);
    assert!(total >= 192 * 108 * 8 + 64 * 36 * 8, "{m}");
    assert_eq!(f.call("node.memory", json!({"limit": 1}))["nodes"].as_array().map(Vec::len), Some(1));
    // Crossed corners are an error on the node, which keeps its last good picture.
    f.call("node.set", json!({"path": "/m", "params": {"corner_tl": [2, 2]}}));
    let r = f.call("node.snapshot", json!({"path": "/m"}));
    assert!(r["error"].as_str().unwrap_or_default().contains("corners"), "{r}");
    assert!((r["stats"]["mean"][0].as_f64().unwrap() - 0.75).abs() < 0.02, "{r}");
    assert_eq!(f.call("gpu.info", json!({}))["errors"], 0);
}

#[test]
fn a_shader_that_fails_inside_a_component_is_listed_without_asking_it() {
    let f = Fixture::new("shader-problems");
    let Some(gpu) = warp() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    let dir = f.engine.session().dir().to_path_buf();
    std::fs::write(
        dir.join("bad.wgsl"),
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return nope; }",
    )
    .unwrap();
    // A param named like one of the node's own fails the same way, before compiling.
    std::fs::write(
        dir.join("reserved.wgsl"),
        "// @param bypass float = 0.5\n@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(1.0); }",
    )
    .unwrap();
    f.call("node.create", json!({"path": "/c", "kind": "comp.base"}));
    for (name, file) in [("bad", "bad.wgsl"), ("reserved", "reserved.wgsl"), ("missing", "missing.wgsl")] {
        f.call(
            "node.create",
            json!({"path": format!("/c/{name}"), "kind": "tex.shader", "params": {"file": file, "resolution": "custom", "width": 4, "height": 4}}),
        );
    }
    f.call("node.create", json!({"path": "/c/mix", "kind": "tex.composite"}));
    for from in ["/c/bad", "/c/reserved", "/c/missing"] {
        f.call("node.connect", json!({"from": from, "to": "/c/mix"}));
    }
    f.call("node.create", json!({"path": "/c/out", "kind": "tex.out"}));
    f.call("node.connect", json!({"from": "/c/mix", "to": "/c/out"}));
    f.call("node.create", json!({"path": "/show", "kind": "tex.null"}));
    f.call("node.connect", json!({"from": "/c/out", "to": "/show"}));
    f.call("node.watch", json!({"path": "/show"}));
    // Shaders compile in the background: the errors arrive frames later.
    let deadline = Instant::now() + Duration::from_secs(60);
    let listed = loop {
        let list = f.call("node.list", json!({"problems": true}));
        let nodes = list["nodes"].as_array().cloned().unwrap_or_default();
        if nodes.iter().filter(|n| n["error"].is_string()).count() >= 3 {
            break nodes;
        }
        assert!(Instant::now() < deadline, "the three shaders were not listed: {list}");
        std::thread::sleep(Duration::from_millis(50));
    };
    let error = |path: &str| -> String {
        listed
            .iter()
            .find(|n| n["path"] == path)
            .and_then(|n| n["error"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    assert!(error("/c/bad").contains("bad.wgsl:1"), "{listed:?}");
    assert!(error("/c/reserved").contains("`bypass` is a param of the node itself"), "{listed:?}");
    assert!(error("/c/missing").contains("missing.wgsl"), "{listed:?}");
    // The whole list says the same, and nodes without a problem carry no field.
    let all = f.call("node.list", json!({}));
    let show = all["nodes"].as_array().unwrap().iter().find(|n| n["path"] == "/show").cloned().unwrap();
    assert_eq!(show.get("error"), None, "{all}");
    assert!(f.call("node.list", json!({"path": "/c"}))["nodes"].to_string().contains("bad.wgsl:1"));
}

#[test]
fn a_shader_that_fails_two_levels_down_marks_both_components_until_it_is_fixed() {
    let f = Fixture::new("errors-inside");
    let Some(gpu) = warp() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    let dir = f.engine.session().dir().to_path_buf();
    let shader = dir.join("step.wgsl");
    std::fs::write(&shader, "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return nope; }").unwrap();
    f.call("node.create", json!({"path": "/outer", "kind": "comp.base"}));
    f.call("node.create", json!({"path": "/outer/inner", "kind": "comp.base"}));
    f.call(
        "node.create",
        json!({"path": "/outer/inner/step", "kind": "tex.shader", "params": {"file": "step.wgsl", "resolution": "custom", "width": 4, "height": 4}}),
    );
    // An unwired port fails too, but the component shows that as an empty socket. It is watched
    // first, so the frame that cooks the shader has cooked it as well.
    f.call("node.create", json!({"path": "/outer/inner/src", "kind": "tex.in"}));
    f.call("node.watch", json!({"path": "/outer/inner/src"}));
    f.call("node.watch", json!({"path": "/outer/inner/step"}));
    let top_level = |f: &Fixture| f.call("node.list", json!({"recursive": false, "problems": true}));
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let list = top_level(&f);
        if list["nodes"].as_array().is_some_and(|n| !n.is_empty()) {
            // Only the component at the top level, naming the shader inside.
            assert_eq!(
                list["nodes"],
                json!([{"path": "/outer", "kind": "comp.base", "errors_inside": ["/outer/inner/step"]}])
            );
            break;
        }
        assert!(Instant::now() < deadline, "the shader's error did not reach /outer: {list}");
        std::thread::sleep(Duration::from_millis(50));
    }
    let all = f.call("node.list", json!({"problems": true}));
    let entry = |path: &str| all["nodes"].as_array().unwrap().iter().find(|n| n["path"] == path).cloned();
    assert_eq!(entry("/outer/inner").unwrap()["errors_inside"], json!(["/outer/inner/step"]), "{all}");
    assert!(
        entry("/outer/inner/src").unwrap()["error"].as_str().unwrap().contains("nothing is wired"),
        "{all}"
    );
    for comp in ["/outer", "/outer/inner"] {
        let info = f.call("node.info", json!({"path": comp}));
        let inside = info["errors_inside"].as_array().cloned().unwrap_or_default();
        assert_eq!(inside.len(), 1, "{info}");
        assert_eq!(inside[0]["path"], "/outer/inner/step", "{info}");
        assert!(inside[0]["error"].as_str().unwrap().contains("step.wgsl:1"), "{info}");
    }
    // Fixed, the shader compiles and both components are clear again.
    std::fs::write(&shader, "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(1.0); }")
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while top_level(&f)["nodes"].as_array().is_some_and(|n| !n.is_empty()) {
        assert!(Instant::now() < deadline, "the fixed shader still marks /outer");
        std::thread::sleep(Duration::from_millis(50));
    }
    for comp in ["/outer", "/outer/inner"] {
        let info = f.call("node.info", json!({"path": comp}));
        assert_eq!(info["errors_inside"], json!([]), "{info}");
    }
    assert_eq!(f.call("node.info", json!({"path": "/outer/inner/step"}))["errors_inside"], Json::Null);
}

#[test]
fn bind_a_param_and_read_channels() {
    let f = Fixture::new("bind");
    f.call(
        "node.create",
        json!({"path": "/c", "kind": "chan.constant", "params": {"value0": 0.5, "name0": "x"}}),
    );
    f.call("node.create", json!({"path": "/m", "kind": "chan.math", "params": {"op": "multiply", "b": 4}}));
    f.call("node.create", json!({"path": "/n", "kind": "tex.noise"}));
    f.call("node.bind", json!({"param": "/m.b", "from": "/c", "channel": "x"}));
    f.call("node.bind", json!({"param": "/n.translate.2", "from": "/c"}));
    f.call("node.connect", json!({"from": "/c", "to": "/m"}));
    let read = f.call("chan.read", json!({"path": "/m", "samples": true}));
    assert_eq!(read["channels"], json!([{"name": "x", "value": 0.25, "samples": [0.25]}]));
    assert_eq!(read["rate"], 60.0);
    let info = f.call("node.info", json!({"path": "/m"}));
    assert_eq!(info["binds"], json!([{"param": "b", "from": "/c:x"}]));
    assert_eq!(info["status"]["bound"], json!({"b": 0.5}));
    eventually("autosave", || f.file().contains(r#"binds: {"translate.2": "c"}"#));
    assert!(f.fail("node.bind", json!({"param": "/n.translate", "from": "/c"})).contains("one at a time"));
    assert!(f.fail("node.bind", json!({"param": "/c.value0", "from": "/m"})).contains("loop"));
    assert!(f.fail("chan.read", json!({"path": "/n"})).contains("no Chan output"));
    f.call("node.unbind", json!({"param": "/m.b"}));
    assert_eq!(f.call("chan.read", json!({"path": "/m"}))["channels"][0]["value"], 2.0);
}

#[test]
fn the_view_cooks_viewers_and_thumbnails_and_publishes_them() {
    let f = Fixture::new("view");
    f.call("node.create", json!({"path": "/lfo", "kind": "chan.lfo"}));
    f.call("node.create", json!({"path": "/c", "kind": "chan.constant", "params": {"value0": 0.25}}));
    let net = f.engine.session().doc().snapshot();
    let lfo = net.resolve(&"/lfo".parse().unwrap()).unwrap();
    let c = net.resolve(&"/c".parse().unwrap()).unwrap();
    f.engine.set_view(crate::ViewRequest {
        viewers: vec![lfo],
        thumbnails: vec![c],
        passive: Vec::new(),
        shown: Vec::new(),
        detail: Some(lfo),
        resolution: false,
        free: Vec::new(),
    });
    eventually("both outputs in the view", || {
        let v = f.engine.view();
        v.outputs.contains_key(&lfo) && v.outputs.contains_key(&c) && v.status.len() == 2
    });
    let v = f.engine.view();
    assert_eq!(v.outputs[&c][0].get::<penumbra_core::Chans>().and_then(|c| c.value(None)), Some(0.25));
    assert!(v.thumbnails == penumbra_graph::ThumbnailMode::Always && v.playing);
    // The LFO is a viewer, so it cooks every frame.
    let before = v.status[&lfo].stats.cooks;
    eventually("the viewer to keep cooking", || f.engine.view().status[&lfo].stats.cooks > before + 3);

    f.call("cook.play", json!({"playing": false}));
    eventually("the clock to stop", || !f.engine.view().playing);
    let frame = f.engine.view().time.unwrap().frame;
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(f.engine.view().time.unwrap().frame, frame);
    f.call("cook.play", json!({}));
    eventually("the clock to run", || f.engine.view().playing);

    // Pictures nobody cooks are shown only while current: the constant stays, a free-running
    // LFO that only the viewer cooked stops being shown once the viewer moves on.
    f.call("node.create", json!({"path": "/lfo2", "kind": "chan.lfo"}));
    let net = f.engine.session().doc().snapshot();
    let lfo2 = net.resolve(&"/lfo2".parse().unwrap()).unwrap();
    f.call("cook.thumbnails", json!({"mode": "when_free"}));
    f.engine.set_view(crate::ViewRequest {
        viewers: vec![lfo, lfo2],
        thumbnails: vec![c, lfo, lfo2],
        passive: Vec::new(),
        shown: Vec::new(),
        detail: None,
        resolution: false,
        free: Vec::new(),
    });
    eventually("all current", || f.engine.view().pictures.len() == 3);
    f.engine.set_view(crate::ViewRequest {
        viewers: vec![lfo],
        thumbnails: vec![c, lfo, lfo2],
        passive: Vec::new(),
        shown: Vec::new(),
        detail: None,
        resolution: false,
        free: Vec::new(),
    });
    eventually("the uncooked LFO hidden", || {
        let v = f.engine.view();
        v.pictures == [c, lfo].into() && !v.outputs.contains_key(&lfo2)
    });
    f.call("cook.thumbnails", json!({"mode": "never"}));
    eventually("no pictures", || {
        let v = f.engine.view();
        v.pictures.is_empty() && v.outputs.contains_key(&lfo)
    });
}

#[test]
fn resolution_analysis_and_optimisation_through_commands() {
    let f = Fixture::new("res");
    let Some(gpu) = crate::testing::gpu() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/c", "kind": "tex.constant", "params": {"width": 480, "height": 270}},
            {"op": "create", "path": "/m", "kind": "tex.mapper"},
            {"op": "create", "path": "/p", "kind": "out.projector"},
            {"op": "connect", "from": "/c", "to": "/m"},
            {"op": "connect", "from": "/m", "to": "/p"},
        ]}),
    );
    let width = || {
        let info = f.call("node.info", json!({"path": "/c"}));
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == "width").unwrap()["value"].clone()
    };
    let node =
        |r: &Json, path: &str| r["nodes"].as_array().unwrap().iter().find(|n| n["path"] == path).cloned();
    let mut report = Json::Null;
    eventually("the chain to cook", || {
        report = f.call("res.analyze", json!({}));
        node(&report, "/c").is_some_and(|n| !n["size"].is_null())
    });
    let c = node(&report, "/c").unwrap();
    assert_eq!((c["verdict"].as_str(), &c["suggested"]), (Some("coarse"), &json!([1920, 1080])), "{report}");
    assert_eq!(node(&report, "/m").unwrap()["verdict"], "ok");
    assert_eq!(report["projectors"][0]["assumed"], true);

    let dry = f.call("res.optimize", json!({"dry_run": true}));
    assert_eq!(dry["changes"], json!([{"path": "/c", "from": [480, 270], "to": [1920, 1080]}]), "{dry}");
    assert_eq!(width(), 480);
    let done = f.call("res.optimize", json!({}));
    assert_eq!(done["history"], "new", "{done}");
    assert_eq!(width(), 1920);
    f.call("history.undo", json!({}));
    assert_eq!(width(), 480);
    assert!(f.fail("res.optimize", json!({"paths": ["/nope"]})).contains("/nope"));

    assert_eq!(f.call("res.overlay", json!({}))["mappers"], 1);
    eventually("the overlay in the view", || f.engine.view().overlay && f.engine.view().resolution.is_some());
    f.call("res.overlay", json!({"on": false}));
    eventually("the overlay gone", || !f.engine.view().overlay && f.engine.view().resolution.is_none());
}

/// A person reads the library one shelf at a time, so a shelf has to stay short enough to read.
#[test]
fn every_shipped_component_has_a_shelf_and_says_what_it_does() {
    const MOST_ON_A_SHELF: usize = 15;
    let f = Fixture::new("shipped-shelves");
    let shipped = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../library");
    f.engine.set_shipped_library(Some(shipped));
    let listed = f.call("comp.library", json!({}));
    let shipped: Vec<&serde_json::Value> =
        listed["components"].as_array().unwrap().iter().filter(|c| c["place"] == "penumbra").collect();
    assert!(!shipped.is_empty(), "{listed}");
    let mut on_shelf = std::collections::BTreeMap::<&str, usize>::new();
    for c in shipped {
        let (shelf, about) = (c["shelf"].as_str().unwrap(), c["about"].as_str().unwrap());
        assert!(!shelf.is_empty(), "no shelf: {c}");
        assert!(!about.is_empty(), "no about: {c}");
        *on_shelf.entry(shelf).or_default() += 1;
    }
    assert!(on_shelf.values().all(|n| *n <= MOST_ON_A_SHELF), "{on_shelf:?}");
}

/// Every shipped component's `@expose` lines name an inner param that exists: one of its kind,
/// one its shader's header declares, or a row of a `chan.constant`.
#[test]
fn every_shipped_component_exposes_params_that_exist() {
    use penumbra_graph::{Network, Params};
    let types = penumbra_ops::builtin_types().unwrap();
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let synthwave = repo.join("examples/music-synthwave");
    let mut files: Vec<(PathBuf, PathBuf)> = vec![(synthwave.join("project.ron"), synthwave.clone())];
    for (dir, root) in [(repo.join("library"), repo.clone()), (synthwave.join("library"), synthwave.clone())]
    {
        for entry in std::fs::read_dir(&dir).unwrap().flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let file = entry.path().join(format!("{name}.comp.ron"));
            if file.is_file() {
                files.push((file, root.clone()));
            }
        }
    }
    assert!(files.len() > 80, "{}", files.len());
    let mut rows = 0;
    for (file, root) in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let content =
            penumbra_project::parse(&text, &types).unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        assert!(!text.contains("\"expose\""), "{}: old form", file.display());
        let ops = penumbra_project::diff(&Content::default(), &content);
        let net = Network::new().apply_with(&types, &ops, Params::Keep).unwrap().network;
        for comp in net.nodes() {
            let mut errors = Vec::new();
            for x in net.exposed_with_errors(&types, comp.id, &mut errors) {
                let at = || format!("{}: {}.{}", file.display(), net.path_of(comp.id).unwrap(), x.name);
                let target = x.target.unwrap_or_else(|e| panic!("{}: {e}", at()));
                let target = net.resolve_alias(&types, &target).unwrap_or_else(|e| panic!("{}: {e}", at()));
                let inner = net
                    .resolve(target.node())
                    .and_then(|id| net.node(id))
                    .unwrap_or_else(|| panic!("{}", at()));
                let desc = types.desc(&inner.kind).unwrap();
                let name = target.param().as_str();
                let known = desc.param_spec(name).is_some()
                    || (inner.kind == penumbra_ops::chan::CONSTANT
                        && (0..penumbra_ops::chan::CONSTANT_MAX_ROWS)
                            .any(|k| penumbra_ops::chan::constant_row(k).1 == name))
                    || inner.params.get("file").and_then(|f| f.as_str()).is_some_and(|f| {
                        let source = std::fs::read_to_string(root.join(f)).unwrap_or_default();
                        penumbra_gpu::header::parse(&source)
                            .is_ok_and(|h| h.params.iter().any(|s| s.name == name))
                    });
                assert!(known, "{}: {target} declares no such param", at());
                rows += 1;
            }
            assert!(errors.is_empty(), "{}: {errors:?}", file.display());
        }
    }
    assert!(rows > 1500, "{rows}");
}

/// Every component that ships (the library, the examples' projects and their libraries), each
/// with the folder its file paths are relative to.
fn shipped_component_files() -> Vec<(PathBuf, PathBuf)> {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut libraries = vec![(repo.join("library"), repo.clone())];
    let mut examples: Vec<PathBuf> =
        std::fs::read_dir(repo.join("examples")).unwrap().flatten().map(|e| e.path()).collect();
    examples.sort();
    for example in examples.into_iter().filter(|e| e.join("project.ron").is_file()) {
        files.push((example.join("project.ron"), example.clone()));
        libraries.push((example.join("library"), example));
    }
    for (dir, root) in libraries.into_iter().filter(|(d, _)| d.is_dir()) {
        let mut entries: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().to_string();
            let file = entry.path().join(format!("{name}.comp.ron"));
            if file.is_file() {
                files.push((file, root.clone()));
            }
        }
    }
    files
}

/// What is wrong with the presets of component `comp` as shipped, one line each that names the
/// component, the choice and the params. A param whose value differs from the chosen entry's
/// means the builder did not choose the entry before saving. A shader param at its default is
/// read from the header of the file the shader names, relative to `root`.
fn preset_faults(
    net: &penumbra_graph::Network,
    types: &penumbra_graph::NodeTypes,
    comp: penumbra_core::NodeId,
    root: &std::path::Path,
) -> Vec<String> {
    let at = net.path_of(comp).map_or_else(|| "?".to_string(), |p| p.to_string());
    let header_default = |t: &penumbra_core::ParamPath| {
        let file = net.node(net.resolve(t.node())?)?.params.get("file")?.as_str()?.to_string();
        let source = std::fs::read_to_string(root.join(file)).ok()?;
        let header = penumbra_gpu::header::parse(&source).ok()?;
        header.params.into_iter().find(|s| s.name == t.param().as_str()).map(|s| s.default)
    };
    let mut faults = Vec::new();
    for p in net.preset_status(types, comp, header_default) {
        let family = format!("{at}, presets of `{}`", p.choice);
        if !p.changed.is_empty() {
            let names: Vec<&str> = p.changed.iter().map(|n| n.as_str()).collect();
            faults.push(format!(
                "{family}: changed against entry `{}`: {}; choose `{}` once before saving",
                p.chosen,
                names.join(", "),
                p.chosen
            ));
        }
        for problem in &p.problems {
            faults.push(format!("{family}: {problem}"));
        }
        if !p.entries.iter().any(|(name, _)| *name == p.chosen) {
            faults.push(format!("{family}: the chosen entry `{}` is not an entry of the choice", p.chosen));
        }
    }
    faults
}

/// The components of a file as it loads: nothing written by presets.
fn loaded(text: &str, types: &penumbra_graph::NodeTypes) -> penumbra_graph::Network {
    use penumbra_graph::{Network, Params};
    let content = penumbra_project::parse(text, types).unwrap();
    let ops = penumbra_project::diff(&Content::default(), &content);
    Network::new().apply_with(types, &ops, Params::Keep).unwrap().network
}

/// A shipped component with presets opens as its chosen entry says: nothing `changed`, no
/// `problems`, and the chosen entry is one of the choice's.
#[test]
fn every_shipped_component_with_presets_opens_as_its_chosen_entry() {
    let types = penumbra_ops::builtin_types().unwrap();
    let files = shipped_component_files();
    assert!(files.len() > 80, "{}", files.len());
    let mut faults = Vec::new();
    for (file, root) in files {
        let text = std::fs::read_to_string(&file).unwrap();
        let net = loaded(&text, &types);
        for comp in net.nodes() {
            for fault in preset_faults(&net, &types, comp.id, &root) {
                faults.push(format!("{}: {fault}", file.display()));
            }
        }
    }
    assert!(faults.is_empty(), "{}", faults.join("\n"));
}

/// The check above finds a tuned value and a value that cannot go in, and names them. A chosen
/// entry the choice lacks cannot be built here: loading refuses it already.
#[test]
fn the_preset_check_names_the_component_the_choice_and_the_params() {
    let types = penumbra_ops::builtin_types().unwrap();
    let text = r#"(
        version: 2,
        nodes: {
            "/rd": (kind: "comp.base", params: {"feed": 0.07, "params": "@param preset choice(coral|maze) = coral\n@param feed float = 0.05 0..0.1\n@expose kill = step.kill\n@preset preset=* feed=0.05 kill=0.06\n@preset preset=maze feed=0.03"}),
            "/ok": (kind: "comp.base", params: {"preset": "maze", "feed": 0.03, "params": "@param preset choice(coral|maze) = coral\n@param feed float = 0.05 0..0.1\n@preset preset=* feed=0.05\n@preset preset=maze feed=0.03"}),
        },
    )"#;
    let net = loaded(text, &types);
    let root = std::path::Path::new(".");
    let id = |p: &str| net.resolve(&penumbra_core::NodePath::parse(p).unwrap()).unwrap();
    let faults = preset_faults(&net, &types, id("/rd"), root);
    assert_eq!(faults.len(), 2, "{faults:?}");
    assert!(
        faults[0].starts_with("/rd, presets of `preset`: changed against entry `coral`: feed;"),
        "{faults:?}"
    );
    assert!(faults[1].starts_with("/rd, presets of `preset`: `kill`"), "{faults:?}");
    assert_eq!(preset_faults(&net, &types, id("/ok"), root), Vec::<String>::new());
}

#[test]
fn a_component_file_that_does_not_parse_stays_listed() {
    let f = Fixture::new("broken-comp");
    let lib = ScratchDir::unborn("engine-broken-comp");
    std::fs::create_dir_all(lib.path()).unwrap();
    std::fs::write(lib.path().join("bad.comp.ron"), "not a component").unwrap();
    f.engine.set_library(Some(lib.to_path_buf()));
    let listed = f.call("comp.library", json!({}));
    assert_eq!(listed["components"][0]["name"], "bad", "{listed}");
    assert_eq!(listed["components"][0]["shelf"], "", "{listed}");
}

#[test]
fn a_component_file_with_a_loop_loads_without_that_wire_and_a_save_keeps_the_old_file() {
    let f = Fixture::new("loop-comp");
    let lib = ScratchDir::unborn("engine-loop-comp");
    std::fs::create_dir_all(lib.path()).unwrap();
    // /loopy/seed feeds the feedback's `initial` and reads /loopy/fade, which reads the
    // feedback: a loop, since `initial` is read in the same frame.
    let text = r#"(version: 2, nodes: {
        "/loopy": (kind: "comp.base"),
        "/loopy/src": (kind: "tex.in"),
        "/loopy/fb": (kind: "tex.feedback", inputs: {"initial": "seed", "previous": "fade"}),
        "/loopy/fade": (kind: "tex.level", params: {"brightness": 0.9}, inputs: {"in": "fb"}),
        "/loopy/seed": (kind: "tex.level", inputs: {"in": "fade"}),
        "/loopy/out": (kind: "tex.out", inputs: {"in": "fade"}),
    })"#;
    let file = lib.path().join("loopy.comp.ron");
    std::fs::write(&file, text).unwrap();
    f.engine.set_library(Some(lib.to_path_buf()));

    let loaded = f.call("comp.load", json!({"file": "loopy"}));
    assert_eq!(loaded["path"], "/loopy", "{loaded}");
    assert_eq!(loaded["file"], file.display().to_string(), "{loaded}");
    let left_out = loaded["left_out"].as_array().cloned().unwrap_or_default();
    assert_eq!(left_out.len(), 1, "{loaded}");
    assert!(
        left_out[0].as_str().unwrap().contains(
            "the connection from /loopy/fade to /loopy/seed (input `in`) would close a loop: \
             /loopy/seed -> /loopy/fb (`initial`) -> /loopy/fade (`in`) -> /loopy/seed (`in`)"
        ),
        "{loaded}"
    );
    assert!(loaded["note"].as_str().unwrap().contains("loopy.comp.ron keeps them"), "{loaded}");
    // Every node, and every wire but that one.
    let inside: Vec<String> = f.call("node.list", json!({"path": "/loopy"}))["nodes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n["path"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(inside, ["/loopy/fade", "/loopy/fb", "/loopy/out", "/loopy/seed", "/loopy/src"]);
    let from = |path: &str| -> Vec<Json> {
        f.call("node.info", json!({"path": path}))["inputs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|i| json!([i["name"], i["from"]]))
            .collect()
    };
    assert!(from("/loopy/fb").contains(&json!(["initial", "/loopy/seed"])));
    assert!(from("/loopy/fb").contains(&json!(["previous", "/loopy/fade"])));
    assert!(from("/loopy/fade").contains(&json!(["in", "/loopy/fb"])));
    assert!(from("/loopy/out").contains(&json!(["in", "/loopy/fade"])));
    assert!(!from("/loopy/seed").contains(&json!(["in", "/loopy/fade"])));
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
    // One undo step, named for what it left out, takes the whole component away.
    let undone = f.call("history.undo", json!({}));
    assert!(undone.to_string().contains("without a wire that would close a loop"), "{undone}");
    assert!(f.call("node.list", json!({}))["nodes"].as_array().unwrap().is_empty());
    f.call("history.redo", json!({}));

    // Saving over the file keeps the old one beside it, since it held the wire.
    let saved = f.call("comp.save", json!({"path": "/loopy"}));
    assert_eq!(saved["replaced"], true, "{saved}");
    let backup = lib.path().join("loopy.comp.ron.bak");
    assert_eq!(saved["backup"], backup.display().to_string(), "{saved}");
    assert_eq!(std::fs::read_to_string(&backup).unwrap(), text);
    // The library does not offer the copy, and the new file loads whole.
    assert_eq!(f.call("comp.library", json!({}))["components"].as_array().unwrap().len(), 1);
    let again = f.call("comp.load", json!({"file": "loopy"}));
    assert_eq!(again.get("left_out"), None, "{again}");
    let resaved = f.call("comp.save", json!({"path": "/loopy"}));
    assert_eq!(resaved.get("backup"), None, "{resaved}");
}

#[test]
fn shipped_components_bring_their_files() {
    let f = Fixture::new("shipped");
    let lib = ScratchDir::unborn("engine-shipped-user");
    f.engine.set_library(Some(lib.to_path_buf()));
    let shipped = ScratchDir::unborn("engine-shipped-lib");
    let folder = shipped.path().join("glowy");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(
        folder.join("glowy.comp.ron"),
        r#"(version: 2, nodes: {
            "/glowy": (kind: "comp.base", params: {"shelf": "looks/soft", "about": "A soft glow."}, pos: [100.0, 50.0]),
            "/glowy/look": (kind: "tex.shader", params: {"file": "library/glowy/look.wgsl"}),
            "/glowy/out": (kind: "tex.out", inputs: {"in": "look"}),
        })"#,
    )
    .unwrap();
    std::fs::write(folder.join("look.wgsl"), "// shipped\n").unwrap();
    std::fs::write(folder.join("preview.png"), b"not copied").unwrap();
    f.engine.set_shipped_library(Some(shipped.to_path_buf()));

    let listed = f.call("comp.library", json!({}));
    assert_eq!(
        listed["components"],
        json!([{
            "name": "glowy",
            "place": "penumbra",
            "file": folder.join("glowy.comp.ron").display().to_string(),
            "shelf": "looks/soft",
            "about": "A soft glow.",
            "preview": folder.join("preview.png").display().to_string(),
        }]),
        "{listed}"
    );
    let loaded = f.call("comp.load", json!({"file": "glowy"}));
    assert_eq!(loaded["copied"], json!(["library/glowy/look.wgsl"]), "{loaded}");
    let project = f.engine.session().dir().to_path_buf();
    let copy = project.join("library").join("glowy").join("look.wgsl");
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "// shipped\n");
    assert!(!project.join("library").join("glowy").join("preview.png").exists());
    // A changed copy in the project stays.
    std::fs::write(&copy, "// mine\n").unwrap();
    let again = f.call("comp.load", json!({"file": "glowy"}));
    assert_eq!(again["kept"], json!(["library/glowy/look.wgsl"]), "{again}");
    assert_eq!(again["path"], "/glowy1");
    // The first copy takes the place the file names; the second, on top of it, goes unplaced.
    assert_eq!(f.call("node.info", json!({"path": "/glowy"}))["pos"], json!([100.0, 50.0]));
    assert_eq!(f.call("node.info", json!({"path": "/glowy1"}))["pos"], json!(null));
    assert_eq!(std::fs::read_to_string(&copy).unwrap(), "// mine\n");
    // penumbra's own stay where they are.
    assert!(f.fail("comp.remove", json!({"name": "glowy"})).contains("ships with penumbra"));
    assert!(folder.join("glowy.comp.ron").is_file());
    // The user's library comes first for the same name.
    let mine = lib.path().join("glowy");
    std::fs::create_dir_all(&mine).unwrap();
    std::fs::copy(folder.join("glowy.comp.ron"), mine.join("glowy.comp.ron")).unwrap();
    let listed = f.call("comp.library", json!({}));
    assert_eq!(listed["components"][0]["place"], "library", "{listed}");
}

#[test]
fn components_group_save_load_and_dissolve() {
    let f = Fixture::new("comps");
    let lib = ScratchDir::unborn("engine-comps-lib");
    f.engine.set_library(Some(lib.to_path_buf()));
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/lfo", "kind": "chan.lfo"},
            {"op": "create", "path": "/gain", "kind": "chan.math"},
            {"op": "create", "path": "/k", "kind": "chan.constant", "params": {"value0": 2.0}},
            {"op": "create", "path": "/sum", "kind": "chan.math"},
            {"op": "connect", "from": "/lfo", "to": "/gain"},
            {"op": "connect", "from": "/gain", "to": "/sum"},
        ]}),
    );
    let r = f.call("comp.collapse", json!({"paths": ["/gain", "/k"], "name": "fx"}));
    assert_eq!(r["path"], "/fx");
    assert_eq!(r["moved"]["/gain"], "/fx/gain");
    // A wire straight into the middle is refused; through the component's input it works.
    let e = f.fail("node.connect", json!({"from": "/lfo", "to": "/fx/gain", "input": "b"}));
    assert!(e.contains("different components"), "{e}");
    let info = f.call("node.info", json!({"path": "/fx"}));
    assert_eq!(info["component"]["inputs"][0]["name"], "lfo_in", "{info}");
    assert_eq!(info["component"]["inputs"][0]["from"], "/lfo");
    assert_eq!(info["component"]["outputs"][0]["name"], "gain_out");
    f.call("node.disconnect", json!({"to": "/fx", "input": "lfo_in"}));
    f.call("node.connect", json!({"from": "/lfo", "to": "/fx", "input": 0}));
    f.call("node.connect", json!({"from": "/fx", "output": "gain_out", "to": "/sum", "input": "b"}));
    // Exposed params act on the inner ones.
    f.call("node.set", json!({"path": "/fx", "params": {"params": "@expose level = k.value0"}}));
    f.call("node.set", json!({"path": "/fx", "params": {"level": 5.0}}));
    let k = f.call("node.info", json!({"path": "/fx/k"}));
    assert_eq!(k["params"][0]["value"], 5.0, "{k}");
    let info = f.call("node.info", json!({"path": "/fx"}));
    assert_eq!(info["component"]["exposed"][0]["value"], 5.0, "{info}");
    let v = f.call("chan.read", json!({"path": "/sum"}));
    assert!(v.to_string().contains("value"), "{v}");

    // Into the library and back, twice.
    let saved = f.call("comp.save", json!({"path": "/fx"}));
    assert_eq!(saved["dropped"].as_array().map(Vec::len), Some(1), "{saved}");
    assert!(lib.path().join("fx.comp.ron").is_file());
    let listed = f.call("comp.library", json!({}));
    assert_eq!(listed["components"][0]["name"], "fx", "{listed}");
    let loaded = f.call("comp.load", json!({"file": "fx"}));
    assert_eq!(loaded["path"], "/fx1");
    let k1 = f.call("node.info", json!({"path": "/fx1/k"}));
    assert_eq!(k1["params"][0]["value"], 5.0);
    assert!(f.fail("comp.load", json!({"file": "nope"})).contains("no component file"));
    // Out of the library again: moved aside, no longer offered.
    let removed = f.call("comp.remove", json!({"name": "fx"}));
    assert!(lib.path().join("removed").join("fx.comp.ron").is_file(), "{removed}");
    assert!(!lib.path().join("fx.comp.ron").exists());
    assert_eq!(f.call("comp.library", json!({}))["components"], json!([]));
    assert!(f.fail("comp.remove", json!({"name": "fx"})).contains("no component file"));

    // Dissolving joins the wires again.
    let r = f.call("comp.expand", json!({"path": "/fx"}));
    assert_eq!(r["moved"]["/fx/gain"], "/gain", "{r}");
    let sum = f.call("node.info", json!({"path": "/sum"}));
    assert_eq!(sum["inputs"][1]["from"], "/gain", "{sum}");
    let gain = f.call("node.info", json!({"path": "/gain"}));
    assert_eq!(gain["inputs"][0]["from"], "/lfo", "{gain}");
    // One undo brings the component back.
    f.call("history.undo", json!({}));
    f.call("node.info", json!({"path": "/fx/gain"}));
}

#[test]
fn grouping_across_geo_mat_light_and_view_wires() {
    let f = Fixture::new("comp-render");
    let Some(gpu) = crate::testing::gpu() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/box", "kind": "geo.primitive", "params": {"size": [2, 1, 1]}},
            {"op": "create", "path": "/shiny", "kind": "mat.phong"},
            {"op": "create", "path": "/paint", "kind": "geo.assign_material"},
            {"op": "create", "path": "/sun", "kind": "light.directional"},
            {"op": "create", "path": "/cam", "kind": "view.camera", "params": {"position": [3, -4, 2]}},
            {"op": "create", "path": "/r", "kind": "tex.render", "params": {"width": 64, "height": 36}},
            {"op": "connect", "from": "/box", "to": "/paint", "input": 0},
            {"op": "connect", "from": "/shiny", "to": "/paint", "input": 1},
            {"op": "connect", "from": "/paint", "to": "/r", "input": 0},
            {"op": "connect", "from": "/sun", "to": "/r", "input": 2},
            {"op": "connect", "from": "/cam", "to": "/r", "input": 3},
        ]}),
    );
    f.call("render.frame", json!({"path": "/r"}));
    let shot = |path: &str, name: &str| {
        let file = f.engine.session().dir().join("shots").join(format!("{name}.png"));
        let r = f.call("node.snapshot", json!({"path": path, "file": file}));
        (std::fs::read(&file).unwrap(), r["stats"].clone())
    };
    let (before, stats) = shot("/r", "before");
    let (lo, hi) = (stats["min"][0].as_f64().unwrap(), stats["max"][0].as_f64().unwrap());
    assert!(hi - lo > 0.1, "the lit box is in the picture: {stats}");

    // The sources into a component: one output port per kind.
    let r = f.call("comp.collapse", json!({"paths": ["/box", "/shiny", "/sun", "/cam"], "name": "src"}));
    assert_eq!(r["path"], "/src", "{r}");
    let kinds = |comp: &str| {
        let doc = f.call("node.list", json!({"path": comp}));
        let mut k: Vec<String> = doc["nodes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|n| n["kind"].as_str().unwrap().to_string())
            .collect();
        k.sort();
        k
    };
    let ports = kinds("/src");
    for port in ["geo.out", "mat.out", "light.out", "view.out"] {
        assert!(ports.iter().any(|k| k == port), "{port} in {ports:?}");
    }
    assert_eq!(shot("/r", "sources").0, before, "the same picture through output ports");
    f.call("comp.expand", json!({"path": "/src"}));
    assert_eq!(shot("/r", "expanded").0, before);

    // The readers into a component: one input port per kind.
    f.call("comp.collapse", json!({"paths": ["/paint", "/r"], "name": "scene"}));
    let ports = kinds("/scene");
    for port in ["geo.in", "mat.in", "light.in", "view.in"] {
        assert!(ports.iter().any(|k| k == port), "{port} in {ports:?}");
    }
    assert_eq!(shot("/scene/r", "readers").0, before, "the same picture through input ports");
    f.call("comp.expand", json!({"path": "/scene"}));
    assert_eq!(shot("/r", "back").0, before);
}

#[test]
fn geometry_through_commands() {
    let f = Fixture::new("geo");
    let Some(gpu) = crate::testing::gpu() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call("node.create", json!({"path": "/box", "kind": "geo.primitive", "params": {"size": [2, 1, 1]}}));
    f.call("node.create", json!({"path": "/ball", "kind": "geo.primitive", "params": {"shape": "sphere"}}));
    f.call(
        "node.create",
        json!({"path": "/up", "kind": "geo.transform", "params": {"translate": [0, 0, 1]}}),
    );
    f.call("node.create", json!({"path": "/both", "kind": "geo.merge"}));
    f.call("node.connect", json!({"from": "/ball", "to": "/up"}));
    f.call("node.connect", json!({"from": "/box", "to": "/both", "input": 0}));
    f.call("node.connect", json!({"from": "/up", "to": "/both", "input": 1}));
    let info = f.call("geo.info", json!({"path": "/both"}));
    assert_eq!(info["parts"][0], json!({"id": 0, "name": "box", "triangles": 12}));
    assert_eq!(info["parts"][1]["name"], "sphere");
    assert_eq!(info["bounds"]["min"], json!([-1.0, -0.5, -0.5]));
    assert_eq!(info["bounds"]["max"][2], 1.5);
    // A geo node's snapshot is its picture.
    let r = f.call("node.snapshot", json!({"path": "/both"}));
    assert_eq!(r["width"], 512);
    // A render needs a camera node: render.frame and the render say so without one.
    f.call("node.create", json!({"path": "/r", "kind": "tex.render", "params": {"width": 64, "height": 36}}));
    f.call("node.connect", json!({"from": "/both", "to": "/r"}));
    assert!(f.fail("render.frame", json!({"path": "/r"})).contains("view.camera"));
    // render.frame points the wired camera at the middle of the geometry, keeping its direction.
    f.call(
        "node.create",
        json!({"path": "/cam", "kind": "view.camera", "params": {"position": [0, -50, 0]}}),
    );
    f.call("node.connect", json!({"from": "/cam", "to": "/r", "input": 3}));
    let framed = f.call("render.frame", json!({"path": "/r"}));
    assert_eq!(framed["camera"], "/cam", "{framed}");
    assert_eq!(framed["target"], json!([0.0, 0.0, 0.5]));
    let y = framed["position"][1].as_f64().unwrap();
    assert!(y < -2.0 && y > -6.0 && framed["position"][0] == 0.0, "{framed}");
    let r = f.call("node.snapshot", json!({"path": "/r"}));
    assert!(r["stats"]["max"][3].as_f64().unwrap() > 0.99, "{r}");
    assert!(f.fail("render.frame", json!({"path": "/box"})).contains("not a tex.render"));
    // The free view: a render's starts at its camera, and draws that camera as a frustum; a
    // geometry's starts framed. Any camera can be given; the viewer asks through the view.
    let free = f.call("view.free", json!({"path": "/r", "width": 96, "height": 54}));
    let eye = free["home"]["eye"].as_array().unwrap();
    assert!((eye[1].as_f64().unwrap() - y).abs() < 1e-6, "{free}");
    assert!((free["home"]["target"][2].as_f64().unwrap() - 0.5).abs() < 1e-6, "{free}");
    assert_eq!((free["width"].clone(), free["lines"].clone()), (json!(96), json!(10)));
    // A relative file lands in the project folder, as node.snapshot's does.
    let free =
        f.call("view.free", json!({"path": "/r", "width": 32, "height": 18, "file": "shots/free.png"}));
    let beside = f.engine.session().dir().join("shots").join("free.png");
    assert_eq!(PathBuf::from(free["file"].as_str().unwrap()), beside, "{free}");
    assert!(beside.is_file());
    let free = f.call(
        "view.free",
        json!({"path": "/both", "camera": {"eye": [0, 0, 9], "target": [0, 0, 0], "roll": 0, "fov": 30}}),
    );
    assert_eq!((free["camera"]["eye"][2].clone(), free["lines"].clone()), (json!(9.0), json!(0)));
    assert!(
        f.fail(
            "view.free",
            json!({"path": "/box", "camera": {"eye": [0, 0, 0], "target": [0, 0, 0], "roll": 0, "fov": 30}})
        )
        .contains("apart")
    );
    f.call("node.create", json!({"path": "/k", "kind": "tex.constant"}));
    assert!(f.fail("view.free", json!({"path": "/k"})).contains("no 3D scene"));
    let net = f.engine.session().doc().snapshot();
    let r = net.resolve(&"/r".parse().unwrap()).unwrap();
    let request = penumbra_ops::freeview::Request { node: r, output: 0, camera: None, size: (80, 40) };
    f.engine.set_view(crate::ViewRequest { viewers: vec![r], free: vec![request], ..Default::default() });
    eventually("the free view in the view", || {
        f.engine.view().free.first().is_some_and(|(_, p)| p.as_ref().is_ok_and(|p| p.tex.size() == (80, 40)))
    });
    f.engine.set_view(crate::ViewRequest::default());
    f.call("node.delete", json!({"path": "/k"}));
    // Orthographic: framing sets the height seen, from the same direction and distance.
    f.call("node.set", json!({"path": "/cam", "params": {"projection": "orthographic"}}));
    let framed = f.call("render.frame", json!({"path": "/r"}));
    let size = framed["size"].as_f64().unwrap();
    // The bounds' sphere (radius 1.5) across the picture's height, a little to spare.
    assert!(size > 2.0 && size < 4.0, "{framed}");
    assert!((framed["position"][1].as_f64().unwrap() - y).abs() < 1e-6, "{framed}");
    let r = f.call("node.snapshot", json!({"path": "/r"}));
    assert!(r["stats"]["max"][3].as_f64().unwrap() > 0.99, "{r}");
    // The free view of an orthographic render starts orthographic and draws its camera as a box.
    let free = f.call("view.free", json!({"path": "/r", "width": 96, "height": 54}));
    assert_eq!((free["home"]["ortho"].as_f64(), free["lines"].clone()), (Some(size), json!(14)), "{free}");
    f.call("node.set", json!({"path": "/cam", "params": {"projection": "perspective"}}));
    // res.analyze waits for the render node to measure what its camera sees of its texture.
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/c", "kind": "tex.constant", "params": {"width": 64, "height": 64}},
            {"op": "create", "path": "/p", "kind": "out.projector"},
            {"op": "connect", "from": "/c", "to": "/r", "input": 1},
            {"op": "connect", "from": "/r", "to": "/p"},
        ]}),
    );
    let node =
        |r: &Json, path: &str| r["nodes"].as_array().unwrap().iter().find(|n| n["path"] == path).cloned();
    let mut report = Json::Null;
    eventually("the texture's need", || {
        report = f.call("res.analyze", json!({}));
        node(&report, "/c").is_some()
    });
    assert_eq!(report["pending"], json!([]), "{report}");
    // A 64 x 36 render on an assumed 1920 x 1080 projector: everything is far too coarse.
    let c = node(&report, "/c").unwrap();
    assert!(c["needed"][0].as_u64().unwrap() > 200 && c["verdict"] == "coarse", "{report}");
    let overlay = f.call("res.overlay", json!({}));
    assert_eq!((overlay["mappers"].as_u64(), overlay["renders"].as_u64()), (Some(0), Some(1)));
    f.call("res.overlay", json!({"on": false}));
    assert!(f.fail("geo.info", json!({"path": "/r"})).contains("Geo"));
}

/// An engine on `dir` (kept when the engine goes), as the app would open it again.
fn open(dir: &std::path::Path) -> (Arc<Engine>, Registry) {
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let session = Arc::new(Session::open(dir, types, &Content::default()).unwrap());
    let engine = Engine::start(session).unwrap();
    let registry = crate::engine_registry(&engine);
    (engine, registry)
}

fn ok(registry: &Registry, method: &str, params: Json) -> Json {
    let r = registry.dispatch(method, &params);
    assert_eq!(r["ok"], true, "{method} {params}: {r}");
    r["result"].clone()
}

fn warp() -> Option<penumbra_gpu::Gpu> {
    crate::testing::gpu()
}

/// A project file that does not load gives an empty document. Its nodes hold nothing, and a
/// snapshot of that must not replace the state the real project left.
#[test]
fn a_project_that_did_not_load_keeps_its_saved_state() {
    let dir = ScratchDir::unborn("engine-state-damaged");
    let Some(gpu) = warp() else { return };
    let start = || {
        let types = Arc::new(penumbra_ops::builtin_types().unwrap());
        let session = Arc::new(Session::open(dir.path(), types, &Content::default()).unwrap());
        let engine = Engine::start(session).unwrap();
        let registry = crate::engine_registry(&engine);
        ok(&registry, "state.config", json!({"interval": 1}));
        engine.attach_gpu(gpu.clone()).unwrap();
        (engine, registry)
    };
    let (engine, r) = start();
    eventually("the start restore", || !engine.state().holding());
    ok(&r, "node.create", json!({"path": "/k", "kind": "chan.constant", "params": {"value0": 2.5}}));
    ok(&r, "node.watch", json!({"path": "/k"}));
    eventually("a cook", || ok(&r, "node.info", json!({"path": "/k"}))["status"]["has_output"] == true);
    ok(&r, "node.lock", json!({"path": "/k"}));
    ok(&r, "state.save", json!({}));
    engine.shutdown();

    let file = dir.path().join("project.ron");
    let state = crate::state::dir_of(dir.path());
    let good = std::fs::read_to_string(&file).unwrap();
    let files = || [crate::state::LATEST, crate::state::PREVIOUS].map(|n| std::fs::read(state.join(n)).ok());
    let before = files();
    assert!(before[0].is_some());
    std::fs::write(&file, &good[..good.len() / 2]).unwrap();
    // Two runs, each past the periodic snapshot and through the one on closing.
    for run in 0..2 {
        let (engine, r) = start();
        std::thread::sleep(Duration::from_millis(2500));
        let refused = r.dispatch("state.save", &json!({}));
        assert!(refused["error"].as_str().is_some_and(|e| e.contains("has not loaded")), "{refused}");
        engine.shutdown();
        assert!(files() == before, "run {run}: the saved state is as the project left it");
    }
    // Repaired while the app runs: the state comes back with the project.
    let (engine, r) = start();
    std::thread::sleep(Duration::from_millis(500));
    std::fs::write(&file, &good).unwrap();
    eventually("the state of the project", || {
        engine.state().status().restore.is_some_and(|s| s.restored == ["/k"])
    });
    assert!(!engine.state().holding());
    ok(&r, "state.save", json!({}));
    engine.shutdown();
}

/// A fresh start asked for a project that does not load is about that project: the next one opened
/// keeps its state, and the first one starts fresh once it loads.
#[test]
fn a_fresh_start_waits_for_its_project_and_leaves_the_next_one_alone() {
    let Some(gpu) = warp() else { return };
    let (a, b) = (ScratchDir::unborn("engine-fresh-a"), ScratchDir::unborn("engine-fresh-b"));
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let open =
        |dir: &ScratchDir| Arc::new(Session::open(dir.path(), types.clone(), &Content::default()).unwrap());
    let latest = |dir: &ScratchDir| crate::state::dir_of(dir.path()).join(crate::state::LATEST);
    let discarded = |dir: &ScratchDir| crate::state::dir_of(dir.path()).join(crate::state::DISCARDED);
    for dir in [&a, &b] {
        let engine = Engine::start(open(dir)).unwrap();
        let r = crate::engine_registry(&engine);
        engine.attach_gpu(gpu.clone()).unwrap();
        eventually("the start restore", || !engine.state().holding());
        ok(&r, "project.settings", json!({"set": {"persist_state": true}}));
        let one = json!({"width": 8, "height": 4});
        ok(&r, "node.create", json!({"path": "/one", "kind": "tex.constant", "params": one}));
        ok(&r, "node.create", json!({"path": "/fb", "kind": "tex.feedback"}));
        ok(&r, "node.connect", json!({"from": "/one", "to": "/fb"}));
        ok(&r, "node.watch", json!({"path": "/fb"}));
        eventually("the loop in a snapshot", || {
            ok(&r, "state.save", json!({}))["nodes"].as_array().is_some_and(|n| n.contains(&json!("/fb")))
        });
        engine.shutdown();
        assert!(latest(dir).exists());
    }
    let file = a.path().join("project.ron");
    let good = std::fs::read_to_string(&file).unwrap();
    std::fs::write(&file, &good[..good.len() / 2]).unwrap();

    let engine = Engine::start(open(&a)).unwrap();
    engine.state().start_fresh(engine.session().dir());
    engine.attach_gpu(gpu).unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(engine.state().holding(), "the project has not loaded");

    engine.open_project(open(&b), crate::engine::Unsaved::Refuse).unwrap();
    eventually("the state of the second project", || !engine.state().holding());
    let report = engine.state().status().restore.unwrap();
    assert!(report.restored.contains(&"/fb".to_string()), "{report:?}");
    assert!(!discarded(&b).exists());

    // Back to the first, repaired by now.
    std::fs::write(&file, &good).unwrap();
    engine.open_project(open(&a), crate::engine::Unsaved::Refuse).unwrap();
    eventually("the fresh start", || discarded(&a).exists());
    let report = engine.state().status().restore.unwrap();
    assert!(!report.restored.contains(&"/fb".to_string()), "{report:?}");
    engine.shutdown();
}

#[test]
fn feedback_and_locked_textures_survive_a_restart() {
    let dir = ScratchDir::unborn("engine-state");
    let Some(gpu) = warp() else { return };
    let shots = dir.path().join("shots");
    let (before_fb, before_hold);
    {
        let (engine, r) = open(dir.path());
        engine.attach_gpu(gpu).unwrap();
        // Operators' state is kept only where the project asks for it.
        let settings = ok(&r, "project.settings", json!({"set": {"persist_state": true}}));
        assert_eq!(settings["settings"][0]["value"], true, "{settings}");
        // A loop that adds 1/16 per frame: black, then brighter until the clock stops.
        let size = json!({"width": 40, "height": 24});
        ok(&r, "node.create", json!({"path": "/black", "kind": "tex.constant", "params": size}));
        let step = json!({"width": 40, "height": 24, "color": [0.0625, 0.03125, 0.0, 1.0]});
        ok(&r, "node.create", json!({"path": "/step", "kind": "tex.constant", "params": step}));
        ok(&r, "node.create", json!({"path": "/fb", "kind": "tex.feedback"}));
        ok(&r, "node.create", json!({"path": "/add", "kind": "tex.composite", "params": {"op": "add"}}));
        ok(&r, "node.connect", json!({"from": "/black", "to": "/fb", "input": "initial"}));
        ok(&r, "node.connect", json!({"from": "/fb", "to": "/add", "input": "in0"}));
        ok(&r, "node.connect", json!({"from": "/step", "to": "/add", "input": "in1"}));
        ok(&r, "node.connect", json!({"from": "/add", "to": "/fb", "input": "previous"}));
        ok(&r, "node.watch", json!({"path": "/add"}));
        // The startup restore found nothing; saving is allowed from then on.
        eventually("the startup restore", || engine.state().status().restore.is_some());
        assert_eq!(engine.state().status().restore.unwrap().note.as_deref(), Some("no saved state"));
        eventually("a few frames of the loop", || {
            let s = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("probe.png")}));
            s["stats"]["mean"][0].as_f64().unwrap() > 0.3
        });
        ok(&r, "cook.play", json!({"playing": false}));
        // A locked node that lost its input: only the state file can bring its picture back.
        ok(&r, "node.create", json!({"path": "/hold", "kind": "tex.null"}));
        ok(&r, "node.connect", json!({"from": "/step", "to": "/hold", "input": 0}));
        ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("hold_probe.png")}));
        ok(&r, "node.lock", json!({"path": "/hold"}));
        ok(&r, "node.disconnect", json!({"to": "/hold", "input": 0}));
        before_fb = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("fb_before.png")}));
        before_hold =
            ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("hold_before.png")}));

        let info = ok(&r, "state.info", json!({}));
        let kept: Vec<&str> =
            info["kept_now"].as_array().unwrap().iter().map(|k| k["path"].as_str().unwrap()).collect();
        assert_eq!(kept, ["/fb", "/hold"], "{info}");
        let saved = ok(&r, "state.save", json!({}));
        assert_eq!(saved["nodes"], json!(["/fb", "/hold"]), "{saved}");
        assert!(saved["bytes"].as_u64().unwrap() > 2 * 40 * 24 * 8, "{saved}");
        engine.shutdown();
        // Closing saved once more: the first file became the previous one.
        assert!(dir.path().join("state").join("previous.pnstate").exists());
        assert!(std::fs::read_to_string(dir.path().join("state").join(".gitignore")).unwrap().contains('*'));
    }
    let mean = |s: &Json| s["stats"]["mean"].clone();
    {
        let (engine, r) = open(dir.path());
        ok(&r, "cook.play", json!({"playing": false}));
        engine.attach_gpu(warp().unwrap()).unwrap();
        eventually("the startup restore", || engine.state().status().restore.is_some());
        let report = engine.state().status().restore.unwrap();
        assert_eq!(report.restored, ["/fb", "/hold"], "{report:?}");
        let fb = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("fb_after.png")}));
        let hold = ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("hold_after.png")}));
        assert_eq!(mean(&fb), mean(&before_fb), "{fb} vs {before_fb}");
        assert_eq!(fb["stats"], before_fb["stats"]);
        assert_eq!(hold["stats"], before_hold["stats"]);
        assert_eq!(
            std::fs::read(shots.join("fb_after.png")).unwrap(),
            std::fs::read(shots.join("fb_before.png")).unwrap()
        );
        // The loop carries on from the restored frame, not from black.
        ok(&r, "node.watch", json!({"path": "/add"}));
        ok(&r, "cook.play", json!({"playing": true}));
        eventually("the loop to move on", || {
            let s = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("probe.png")}));
            s["stats"]["mean"][0].as_f64().unwrap() > before_fb["stats"]["mean"][0].as_f64().unwrap()
        });

        // A damaged latest file: moved aside, the previous one is used.
        ok(&r, "cook.play", json!({"playing": false}));
        let state = dir.path().join("state");
        let latest = std::fs::read(state.join("latest.pnstate")).unwrap();
        std::fs::write(state.join("latest.pnstate"), &latest[..latest.len() / 2]).unwrap();
        let report = ok(&r, "state.restore", json!({}));
        assert!(report["file"].as_str().unwrap().ends_with("previous.pnstate"), "{report}");
        assert!(report["broken"][0][1].as_str().unwrap().contains("truncated"), "{report}");
        assert!(state.join("broken.pnstate").exists());
        // A file that is not one at all, named explicitly: an error, nothing touched.
        std::fs::write(state.join("junk.pnstate"), b"definitely not a state file, just some text").unwrap();
        let reply = r.dispatch("state.restore", &json!({"file": state.join("junk.pnstate")}));
        assert_eq!(reply["ok"], false);
        assert!(reply["error"].as_str().unwrap().contains("not a penumbra state file"), "{reply}");
        assert_eq!(ok(&r, "gpu.info", json!({}))["errors"], 0);

        // Discarding: the loop starts over, the files go, the locked picture stays.
        ok(&r, "state.save", json!({}));
        ok(&r, "state.save", json!({}));
        let done = ok(&r, "state.discard", json!({}));
        assert!(done["done"].as_str().unwrap().contains("started fresh: 1 nodes"), "{done}");
        assert!(state.join("discarded.pnstate").exists());
        assert!(!state.join("previous.pnstate").exists());
        eventually("the loop to start over", || {
            let s = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("probe.png")}));
            s["stats"]["mean"][0].as_f64().unwrap() < before_fb["stats"]["mean"][0].as_f64().unwrap()
        });
        let hold = ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("probe.png")}));
        assert_eq!(hold["stats"], before_hold["stats"]);
        // Off again: closing keeps the locked node only.
        ok(&r, "project.settings", json!({"set": {"persist_state": null}}));
        engine.shutdown();
    }
    {
        let (engine, r) = open(dir.path());
        engine.attach_gpu(warp().unwrap()).unwrap();
        eventually("the startup restore", || engine.state().status().restore.is_some());
        let report = engine.state().status().restore.unwrap();
        assert_eq!(report.restored, ["/hold"], "{report:?}");
        assert!(report.skipped.is_empty(), "/fb was not written: {report:?}");
        // On, and the loop is kept again.
        ok(&r, "project.settings", json!({"set": {"persist_state": true}}));
        ok(&r, "node.watch", json!({"path": "/add"}));
        eventually("the loop in a snapshot", || {
            ok(&r, "state.save", json!({}))["nodes"] == json!(["/fb", "/hold"])
        });
        engine.shutdown();
    }
    {
        // A fresh start (`--fresh`): the loop's state is left out, the locked node is not.
        let (engine, _r) = open(dir.path());
        engine.state().start_fresh(engine.session().dir());
        engine.attach_gpu(warp().unwrap()).unwrap();
        eventually("the startup restore", || engine.state().status().restore.is_some());
        let report = engine.state().status().restore.unwrap();
        assert_eq!(report.restored, ["/hold"], "{report:?}");
        assert_eq!(report.skipped, [("/fb".to_string(), "left out: a fresh start".to_string())]);
        engine.shutdown();
    }
}

/// A step a half float cannot hold: 1 + 1/8192 rounds back to 1 in 16 bits.
const NUDGE: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    return textureLoad(in0, vec2i(v.pos.xy), 0) + vec4f(1.0 / 8192.0, 0.0, 0.0, 0.0);
}
";

#[test]
fn a_loop_in_32_bit_floats_keeps_steps_half_floats_lose_and_survives_a_restart() {
    let dir = ScratchDir::unborn("engine-state-float");
    let Some(gpu) = warp() else { return };
    let shots = dir.path().join("shots");
    std::fs::create_dir_all(dir.path()).unwrap();
    std::fs::write(dir.path().join("nudge.wgsl"), NUDGE).unwrap();
    let red = |s: &Json| s["stats"]["mean"][0].as_f64().unwrap();
    let before;
    {
        let (engine, r) = open(dir.path());
        engine.attach_gpu(gpu).unwrap();
        ok(&r, "project.settings", json!({"set": {"persist_state": true}}));
        let one = json!({"width": 8, "height": 4, "color": [1.0, 1.0, 1.0, 1.0]});
        ok(&r, "node.create", json!({"path": "/one", "kind": "tex.constant", "params": one}));
        ok(&r, "node.create", json!({"path": "/fb", "kind": "tex.feedback"}));
        for (path, format) in [("/half", "16f"), ("/float", "32f")] {
            let params = json!({"file": "nudge.wgsl", "format": format, "iterations": 4});
            ok(&r, "node.create", json!({"path": path, "kind": "tex.shader", "params": params}));
        }
        ok(&r, "node.connect", json!({"from": "/one", "to": "/half", "input": "in0"}));
        ok(&r, "node.connect", json!({"from": "/one", "to": "/fb", "input": "initial"}));
        ok(&r, "node.connect", json!({"from": "/fb", "to": "/float", "input": "in0"}));
        ok(&r, "node.connect", json!({"from": "/float", "to": "/fb", "input": "previous"}));
        ok(&r, "node.watch", json!({"path": "/float"}));
        ok(&r, "node.watch", json!({"path": "/half"}));
        eventually("the startup restore", || engine.state().status().restore.is_some());
        // Four passes of 1/8192 each: half floats round every one of them back to 1.
        eventually("the 16f shader", || {
            r.dispatch("node.snapshot", &json!({"path": "/half", "file": shots.join("half.png")}))["ok"]
                == true
        });
        let half = ok(&r, "node.snapshot", json!({"path": "/half", "file": shots.join("half.png")}));
        assert_eq!(red(&half), 1.0, "{half}");
        // The loop in 32-bit floats adds them up, frame after frame.
        eventually("a few frames of the 32f loop", || {
            let s = r.dispatch("node.snapshot", &json!({"path": "/fb", "file": shots.join("probe.png")}));
            s["ok"] == true && red(&s["result"]) > 1.0 + 40.0 / 8192.0
        });
        ok(&r, "cook.play", json!({"playing": false}));
        before = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("before.png")}));
        let steps = (red(&before) - 1.0) * 8192.0;
        assert!((steps - steps.round()).abs() < 1e-3, "whole steps of 1/8192: {before}");
        let saved = ok(&r, "state.save", json!({}));
        assert_eq!(saved["nodes"], json!(["/fb"]), "{saved}");
        assert!(saved["bytes"].as_u64().unwrap() > 8 * 4 * 16, "16 bytes a pixel: {saved}");
        assert_eq!(ok(&r, "gpu.info", json!({}))["errors"], 0);
        engine.shutdown();
    }
    let state = dir.path().join("state").join("latest.pnstate");
    let saved = crate::state::read_path(&state, &crate::state::StateLimits::default()).unwrap();
    assert!(matches!(saved.nodes[0].items[..], [crate::state::SavedItem::Tex { float: true, .. }]));
    {
        let (engine, r) = open(dir.path());
        ok(&r, "cook.play", json!({"playing": false}));
        engine.attach_gpu(warp().unwrap()).unwrap();
        eventually("the startup restore", || engine.state().status().restore.is_some());
        let report = engine.state().status().restore.unwrap();
        assert_eq!(report.restored, ["/fb"], "{report:?}");
        let after = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("after.png")}));
        assert_eq!(after["stats"], before["stats"], "restored as saved, in 32-bit floats");
        engine.shutdown();
    }
}

#[test]
fn node_reset_starts_a_loop_over_and_leaves_locked_nodes_alone() {
    let dir = ScratchDir::unborn("engine-reset");
    let Some(gpu) = warp() else { return };
    let shots = dir.path().join("shots");
    let (engine, r) = open(dir.path());
    engine.attach_gpu(gpu).unwrap();
    let size = json!({"width": 40, "height": 24});
    ok(&r, "node.create", json!({"path": "/black", "kind": "tex.constant", "params": size}));
    let step = json!({"width": 40, "height": 24, "color": [0.0625, 0.03125, 0.0, 1.0]});
    ok(&r, "node.create", json!({"path": "/step", "kind": "tex.constant", "params": step}));
    ok(&r, "node.create", json!({"path": "/fb", "kind": "tex.feedback"}));
    ok(&r, "node.create", json!({"path": "/add", "kind": "tex.composite", "params": {"op": "add"}}));
    ok(&r, "node.connect", json!({"from": "/black", "to": "/fb", "input": "initial"}));
    ok(&r, "node.connect", json!({"from": "/fb", "to": "/add", "input": "in0"}));
    ok(&r, "node.connect", json!({"from": "/step", "to": "/add", "input": "in1"}));
    ok(&r, "node.connect", json!({"from": "/add", "to": "/fb", "input": "previous"}));
    ok(&r, "node.watch", json!({"path": "/add"}));
    eventually("a few frames of the loop", || {
        let s = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("probe.png")}));
        s["stats"]["mean"][0].as_f64().unwrap() > 0.3
    });
    ok(&r, "cook.play", json!({"playing": false}));
    // A locked node holding a picture its input no longer gives.
    ok(&r, "node.create", json!({"path": "/hold", "kind": "tex.null"}));
    ok(&r, "node.connect", json!({"from": "/step", "to": "/hold", "input": 0}));
    ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("probe.png")}));
    ok(&r, "node.lock", json!({"path": "/hold"}));
    ok(&r, "node.disconnect", json!({"to": "/hold", "input": 0}));
    let hold_before = ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("hold.png")}));
    // A component stands for the stateful nodes inside it.
    ok(&r, "node.create", json!({"path": "/c", "kind": "comp.base"}));
    ok(&r, "node.create", json!({"path": "/c/cache", "kind": "tex.cache"}));
    ok(&r, "node.create", json!({"path": "/c/plain", "kind": "tex.null"}));

    let done = ok(&r, "node.reset", json!({"paths": ["/fb", "/hold", "/step", "/c"]}));
    assert_eq!(done["reset"], json!(["/fb", "/c/cache"]), "{done}");
    assert_eq!(done["locked"], json!(["/hold"]), "{done}");
    assert_eq!(done["stateless"], json!(["/step"]), "{done}");
    assert!(done["message"].as_str().unwrap().starts_with("reset /fb, /c/cache"), "{done}");
    // The loop shows its initial input again, though the clock stands still.
    let fb = ok(&r, "node.snapshot", json!({"path": "/fb", "file": shots.join("fb.png")}));
    assert!(fb["stats"]["mean"][0].as_f64().unwrap() < 0.1, "{fb}");
    let hold = ok(&r, "node.snapshot", json!({"path": "/hold", "file": shots.join("hold.png")}));
    assert_eq!(hold["stats"], hold_before["stats"]);
    // One path works too; nothing stateful is not an error, a missing node is.
    let one = ok(&r, "node.reset", json!({"path": "/black"}));
    assert_eq!(one["message"], "nothing to reset; no state: /black", "{one}");
    assert!(
        r.dispatch("node.reset", &json!({"path": "/nope"}))["error"].as_str().unwrap().contains("no node")
    );
    assert_eq!(r.dispatch("node.reset", &json!({}))["ok"], false);
    engine.shutdown();
}

#[test]
fn nothing_is_saved_before_the_saved_state_was_read() {
    let f = Fixture::new("state-hold");
    // No GPU, so the startup restore has not happened: saving would overwrite the file.
    assert!(f.fail("state.save", json!({})).contains("not been read back"));
    assert_eq!(f.call("state.info", json!({}))["status"]["holding"], true);
    // Saying not to restore lifts that; a locked channel node is kept without any GPU.
    f.call("state.config", json!({"restore_on_start": false, "interval": 5}));
    f.call("node.create", json!({"path": "/k", "kind": "chan.constant", "params": {"value0": 2.5}}));
    f.call("node.watch", json!({"path": "/k"}));
    eventually("a cook", || f.call("node.info", json!({"path": "/k"}))["status"]["has_output"] == true);
    f.call("node.lock", json!({"path": "/k"}));
    let saved = f.call("state.save", json!({}));
    assert_eq!(saved["nodes"], json!(["/k"]), "{saved}");
    assert_eq!(f.call("state.info", json!({}))["persist"], false, "off by default");
    assert!(f.fail("project.settings", json!({"set": {"persist": true}})).contains("persist_state"));
    assert!(f.fail("project.settings", json!({"set": {"persist_state": 1}})).contains("true or false"));
    assert!(f.fail("state.config", json!({"interval": 0})).contains("seconds"));
    // Restoring without a GPU is refused by the command (textures could not be uploaded).
    assert!(f.fail("state.restore", json!({})).contains("no GPU"));
    let stats = f.call("cook.stats", json!({"reset": true}));
    assert!(stats["passes"].as_u64().unwrap() > 0, "{stats}");
    let p = f.call("system.process", json!({}));
    assert!(p["process"]["private_bytes"].as_u64().unwrap() > 0, "{p}");
    let m = f.call("cook.meter", json!({"samples": true}));
    assert!(m["passes"].as_u64().unwrap() > 0 && m["smoothed_ms"].as_f64().unwrap() > 0.0, "{m}");
    assert_eq!(m["passes"].as_u64(), m["samples"].as_array().map(|s| s.len() as u64), "{m}");
    assert_eq!((&m["gpu"]["state"], &m["gpu"]["smoothed_ms"]), (&json!("no GPU"), &Json::Null), "{m}");
    let prof = f.call("cook.profile", json!({"reset": true}));
    assert!(prof["frames"].as_u64().unwrap() > 0 && prof["passes"].as_u64().unwrap() > 0, "{prof}");
    assert!(
        prof["frame_ms"]["total"].as_f64().unwrap() >= prof["frame_ms"]["cook"].as_f64().unwrap(),
        "{prof}"
    );
    let k = prof["nodes"].as_array().and_then(|n| n.iter().find(|n| n["path"] == "/k"));
    assert_eq!(k.map(|k| k["kind"].clone()), Some(json!("chan.constant")), "{prof}");
    assert_eq!(prof["groups"][0]["path"], "/k", "{prof}");
    assert_eq!(prof["gpu"]["state"], "no GPU", "{prof}");
    assert_eq!(k.map(|k| k["gpu_ms"].clone()), Some(Json::Null), "{prof}");
    assert!(f.fail("cook.profile", json!({"under": "/nowhere"})).contains("no node"));
}

#[test]
fn cook_profile_times_the_gpu_per_node_while_asked() {
    let Some((_turn, gpu)) = crate::testing::own_gpu() else { return };
    let f = Fixture::new("gpu-profile");
    let supported = gpu.timing_state() != penumbra_gpu::TimingState::Unsupported;
    f.engine.attach_gpu(gpu).unwrap();
    f.call(
        "node.create",
        json!({"path": "/n", "kind": "tex.noise", "params": {"width": 256, "height": 256, "speed": 1}}),
    );
    f.call("node.create", json!({"path": "/l", "kind": "chan.lfo"}));
    f.call("node.watch", json!({"path": "/n"}));
    f.call("node.watch", json!({"path": "/l"}));
    eventually("a cook", || f.call("node.info", json!({"path": "/n"}))["status"]["has_output"] == true);
    let first = f.call("cook.profile", json!({"reset": true}));
    if !supported {
        assert_eq!(first["gpu"]["state"], "unsupported", "{first}");
        return;
    }
    // Timing was off until this call, so nothing was measured yet.
    assert_eq!(first["gpu"]["frames"], 0, "{first}");
    let node = |prof: &Json, path: &str| {
        prof["nodes"]
            .as_array()
            .and_then(|n| n.iter().find(|n| n["path"] == path))
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(node(&first, "/n")["gpu_ms"], Json::Null, "{first}");
    let mut prof = Json::Null;
    eventually("timed passes", || {
        prof = f.call("cook.profile", json!({}));
        prof["gpu"]["frames"].as_u64().is_some_and(|n| n >= 3)
    });
    assert_eq!(prof["gpu"]["state"], "on", "{prof}");
    let noise = node(&prof, "/n")["gpu_ms"].as_f64().unwrap_or(0.0);
    assert!(noise > 0.0, "{prof}");
    assert_eq!(node(&prof, "/l")["gpu_ms"], 0.0, "a channel node has no GPU work: {prof}");
    assert!(prof["gpu"]["nodes_ms"].as_f64().unwrap_or(0.0) >= noise, "{prof}");
    assert!(
        prof["kinds"].as_array().unwrap().iter().any(|k| k["kind"] == "tex.noise" && k["gpu_ms"] == noise)
    );
    // Switched off, it says so and stops measuring.
    let off = f.call("cook.profile", json!({"gpu": false, "reset": true}));
    assert_eq!(off["gpu"]["state"], "on", "the state before the call: {off}");
    let after = f.call("cook.profile", json!({"gpu": false}));
    assert_eq!(after["gpu"]["state"], "off", "{after}");
}

#[test]
fn cook_meter_shows_gpu_time_only_while_asked() {
    let Some((_turn, gpu)) = crate::testing::own_gpu() else { return };
    let f = Fixture::new("gpu-meter");
    let supported = gpu.timing_state() != penumbra_gpu::TimingState::Unsupported;
    f.engine.attach_gpu(gpu).unwrap();
    f.call(
        "node.create",
        json!({"path": "/n", "kind": "tex.noise", "params": {"width": 256, "height": 256, "speed": 1}}),
    );
    f.call("node.watch", json!({"path": "/n"}));
    eventually("a cook", || f.call("node.info", json!({"path": "/n"}))["status"]["has_output"] == true);
    let m = f.call("cook.meter", json!({}));
    let off = if supported { "off" } else { "unsupported" };
    assert_eq!(m["gpu"]["state"], off, "{m}");
    assert_eq!((&m["gpu"]["passes"], &m["gpu"]["smoothed_ms"]), (&json!(0), &Json::Null), "no fake 0: {m}");
    assert!(f.fail("cook.meter", json!({"time_gpu": 61})).contains("0 to 60"));
    if !supported {
        let m = f.call("cook.meter", json!({"time_gpu": 5}));
        assert_eq!(
            (&m["gpu"]["state"], &m["gpu"]["smoothed_ms"]),
            (&json!("unsupported"), &Json::Null),
            "{m}"
        );
        return;
    }
    let mut m = Json::Null;
    eventually("timed passes", || {
        m = f.call("cook.meter", json!({"time_gpu": 5, "samples": true}));
        m["gpu"]["passes"].as_u64().is_some_and(|n| n >= 3)
    });
    assert_eq!(m["gpu"]["state"], "on", "{m}");
    assert!(m["gpu"]["smoothed_ms"].as_f64().is_some_and(|ms| ms > 0.0), "{m}");
    assert_eq!(m["gpu"]["nodes"][0]["path"], "/n", "{m}");
    assert_eq!(m["gpu"]["nodes"][0]["kind"], "tex.noise", "{m}");
    assert_eq!(m["gpu"]["samples"].as_array().map(Vec::len), m["gpu"]["passes"].as_u64().map(|n| n as usize));
    // The meter's timing leaves cook.profile's sums alone and is cut short by `gpu: false`.
    let prof = f.call("cook.profile", json!({"gpu": false}));
    assert!(prof["gpu"]["frames"].as_u64().is_some_and(|n| n >= 3), "{prof}");
    let after = f.call("cook.profile", json!({"gpu": false}));
    assert_eq!(after["gpu"]["state"], "off", "{after}");
}

#[path = "pulse_tests.rs"]
mod pulse_tests;

#[path = "osc_tests.rs"]
mod osc_tests;

#[path = "midi_tests.rs"]
mod midi_tests;

#[path = "prolink_tests.rs"]
mod prolink_tests;

#[path = "http_tests.rs"]
mod http_tests;

#[path = "keyboard_tests.rs"]
mod keyboard_tests;

#[path = "tempo_tests.rs"]
mod tempo_tests;

#[path = "buttons_tests.rs"]
mod buttons_tests;

#[path = "bind_tests.rs"]
mod bind_tests;

#[path = "follow_tests.rs"]
mod follow_tests;

#[path = "dropdown_tests.rs"]
mod dropdown_tests;

#[path = "restart_tests.rs"]
mod restart_tests;

#[path = "preset_tests.rs"]
mod preset_tests;
#[path = "switch_tests.rs"]
mod switch_tests;

#[path = "simulation_tests.rs"]
mod simulation_tests;

#[path = "mouse_tests.rs"]
mod mouse_tests;

#[path = "net_tests.rs"]
mod net_tests;
#[path = "web_tests.rs"]
mod web_tests;

#[path = "dmx_tests.rs"]
mod dmx_tests;

#[path = "audio_tests.rs"]
mod audio_tests;

#[path = "video_out_tests.rs"]
mod video_out_tests;

#[path = "audio_file_out_tests.rs"]
mod audio_file_out_tests;

#[path = "table_out_tests.rs"]
mod table_out_tests;

#[path = "mesh_out_tests.rs"]
mod mesh_out_tests;

#[path = "projector_tests.rs"]
mod projector_tests;

#[path = "flatfield_tests.rs"]
mod flatfield_tests;

#[path = "scan_capture_tests.rs"]
mod scan_capture_tests;

#[path = "tracking_loop_tests.rs"]
mod tracking_loop_tests;

#[test]
fn copy_and_paste_nodes() {
    let f = Fixture::new("clipboard");
    f.call(
        "node.batch",
        json!({"ops": [
            {"op": "create", "path": "/lfo", "kind": "chan.lfo"},
            {"op": "create", "path": "/gain", "kind": "chan.math"},
            {"op": "create", "path": "/k", "kind": "chan.constant", "params": {"value0": 2.0}},
            {"op": "connect", "from": "/lfo", "to": "/gain"},
            {"op": "connect", "from": "/k", "to": "/gain", "input": 1},
            {"op": "create", "path": "/scene", "kind": "comp.base"},
        ]}),
    );
    // A locked node's copy holds what the original held, not what its params would make now.
    assert_eq!(f.call("chan.read", json!({"path": "/k"}))["channels"][0]["value"], 2.0);
    f.call("node.lock", json!({"path": "/k"}));
    f.call("node.set", json!({"path": "/k", "params": {"value0": 5.0}}));
    let c = f.call("node.copy", json!({"paths": ["/gain", "/k"]}));
    assert_eq!(c["nodes"], json!(["/gain", "/k"]), "{c}");
    assert_eq!(c["held"], 1, "{c}");
    assert!(c["text"].as_str().unwrap().starts_with("// penumbra nodes"), "{c}");

    let r = f.call("node.paste", json!({}));
    assert_eq!(r["pasted"], json!(["/gain1", "/k1"]), "{r}");
    assert_eq!(r["dropped"], json!([]));
    let gain1 = f.call("node.info", json!({"path": "/gain1"}));
    assert_eq!(gain1["inputs"][0]["from"], "/lfo", "{gain1}");
    assert_eq!(gain1["inputs"][1]["from"], "/k1", "{gain1}");
    assert_eq!(f.call("chan.read", json!({"path": "/k1"}))["channels"][0]["value"], 2.0);

    // Into a component: the wire from /lfo cannot cross its edge and is listed.
    let r = f.call("node.paste", json!({"into": "/scene"}));
    assert_eq!(r["pasted"], json!(["/scene/gain", "/scene/k"]), "{r}");
    assert_eq!(r["dropped"], json!(["/scene/gain input `a` from /lfo"]), "{r}");
    // One undo step each.
    f.call("history.undo", json!({}));
    assert!(f.fail("node.info", json!({"path": "/scene/gain"})).contains("no node"));

    // Cut is copy plus delete, one undo step; the text pastes as given, too.
    let cut = f.call("node.cut", json!({"paths": ["/gain1", "/k1"]}));
    assert!(f.fail("node.info", json!({"path": "/gain1"})).contains("no node"));
    let text = cut["text"].as_str().unwrap().to_string();
    let r = f.call("node.paste", json!({"text": text, "into": "/scene"}));
    assert_eq!(r["pasted"], json!(["/scene/gain1", "/scene/k1"]), "{r}");
    f.call("history.undo", json!({}));
    f.call("history.undo", json!({}));
    f.call("node.info", json!({"path": "/gain1"}));
    assert!(f.fail("node.paste", json!({"text": "hello"})).contains("copied nodes"));
    assert!(f.fail("node.paste", json!({"into": "/k"})).contains("cannot hold"));
    assert!(f.fail("node.copy", json!({"paths": ["/k", "/scene/k"]})).contains("no node"));
}

#[test]
fn another_project_opens_while_the_engine_keeps_running() {
    let f = Fixture::new("switch-a");
    let other = ScratchDir::unborn("engine-switch-b");
    f.call("node.create", json!({"path": "/lfo", "kind": "chan.lfo"}));
    let first = f.engine.session().file().to_path_buf();
    let before = f.engine.view().pass;
    eventually("a few passes", || f.engine.view().pass > before + 2);

    assert!(f.fail("project.open", json!({"dir": other.path()})).contains("project.new"));
    let r = f.call("project.new", json!({"dir": other.path()}));
    assert_eq!(r["switched"], true);
    assert_eq!(f.engine.generation(), 1);
    // The old project's change was written on the way out, the new one is empty.
    assert!(std::fs::read_to_string(&first).unwrap().contains("/lfo"));
    assert_eq!(f.call("node.list", json!({}))["nodes"], json!([]));
    assert!(f.fail("project.new", json!({"dir": other.path()})).contains("project.open"));

    // The cook thread runs for the new project, and pass numbers keep growing.
    let at_switch = f.engine.view().pass;
    assert!(at_switch >= before);
    f.call("node.create", json!({"path": "/n", "kind": "chan.noise"}));
    f.call("node.watch", json!({"path": "/n"}));
    eventually("/n to cook", || {
        f.call("node.info", json!({"path": "/n"}))["status"]["cooks"].as_u64().unwrap_or(0) > 2
    });
    assert!(f.engine.view().pass > at_switch);

    // Back to the first one: its node is there again; opening the open project is a no-op.
    let dir = first.parent().unwrap().to_path_buf();
    assert_eq!(f.call("project.open", json!({"dir": dir}))["switched"], true);
    assert_eq!(f.call("node.list", json!({}))["nodes"][0]["path"], "/lfo");
    assert_eq!(f.call("project.open", json!({"dir": dir}))["switched"], false);
    assert_eq!(f.engine.generation(), 2);
    assert!(std::fs::read_to_string(other.path().join(penumbra_project::FILE_NAME)).unwrap().contains("/n"));
    // No recent file is set in tests, so nothing is listed.
    assert_eq!(f.call("project.recent", json!({}))["recent"], json!([]));
}

#[test]
fn work_for_a_project_is_refused_once_another_opened() {
    let f = Fixture::new("switch-generation");
    let other = ScratchDir::unborn("engine-switch-generation-b");
    f.call("node.create", json!({"path": "/k", "kind": "chan.constant"}));
    let (session, generation) = f.engine.current();
    assert_eq!(f.engine.on_cook_in(generation, |_| 1).unwrap(), 1);
    let id = session.doc().snapshot().resolve(&"/k".parse().unwrap()).unwrap();
    f.call("project.new", json!({"dir": other.path()}));
    let (_, now) = f.engine.current();
    assert_eq!(now, generation + 1);
    // The old project's session and node id would land in the new project's cooker.
    let e = f.engine.on_cook_in(generation, |_| 1).unwrap_err();
    assert!(e.0.contains("another project"), "{e}");
    let e = crate::commands::cook_now_in(&f.engine, &session, generation, id, 0).unwrap_err();
    assert!(e.0.contains("another project"), "{e}");
    assert_eq!(f.engine.on_cook_in(now, |_| 2).unwrap(), 2);
}

#[test]
fn a_panic_while_opening_a_project_opens_the_old_one_again() {
    let f = Fixture::new("switch-panic");
    f.call("node.create", json!({"path": "/n", "kind": "chan.noise"}));
    f.call("node.watch", json!({"path": "/n"}));
    let r = f
        .engine
        .replace_project(true, crate::engine::Unsaved::Refuse, || panic!("a project that cannot be made"));
    assert!(r.unwrap_err().0.contains("panic"));
    assert_eq!(f.engine.generation(), 0);
    // The cook thread runs again for the old project (a new one: what it watched is gone).
    f.call("node.watch", json!({"path": "/n"}));
    let cooks = || f.call("node.info", json!({"path": "/n"}))["status"]["cooks"].as_u64().unwrap_or(0);
    let before = cooks();
    eventually("/n to cook again", || cooks() > before + 2);
}

#[test]
fn saving_the_state_goes_on_while_stepping() {
    let f = Fixture::new("state-stepping");
    f.call("state.config", json!({"restore_on_start": false}));
    f.call("node.create", json!({"path": "/k", "kind": "chan.constant", "params": {"value0": 2.5}}));
    f.call("node.create", json!({"path": "/t", "kind": "table.text", "params": {"text": "a b"}}));
    f.call("node.watch", json!({"path": "/k"}));
    f.call("node.watch", json!({"path": "/t"}));
    eventually("a cook", || {
        ["/k", "/t"].iter().all(|p| f.call("node.info", json!({"path": p}))["status"]["has_output"] == true)
    });
    f.call("node.lock", json!({"path": "/k"}));
    f.call("node.lock", json!({"path": "/t"}));
    // The cooker holds them as locked from its next pass on.
    eventually("the locked nodes", || {
        f.call("state.info", json!({}))["kept_now"].as_array().map(Vec::len) == Some(2)
    });
    f.call("cook.stepping", json!({"on": true}));
    // No pass runs on its own now; the snapshot still has to go through.
    let saved = f.call("state.save", json!({"timeout": 5}));
    assert_eq!(saved["nodes"], json!(["/k", "/t"]), "{saved}");
    f.call("state.save", json!({"timeout": 5}));
    // Discarding writes the new file first, then keeps the one from before as `discarded`.
    let state = f.engine.state_dir();
    let done = f.call("state.discard", json!({}));
    assert!(done["done"].as_str().unwrap().starts_with("started fresh"), "{done}");
    assert!(!done["done"].as_str().unwrap().contains("not on disk"), "{done}");
    assert!(state.join("latest.pnstate").exists() && state.join("discarded.pnstate").exists());
    assert!(!state.join("previous.pnstate").exists());
    let back = crate::state::read_path(&state.join("latest.pnstate"), &Default::default()).unwrap();
    assert_eq!(back.nodes.iter().map(|n| n.path.as_str()).collect::<Vec<_>>(), ["/k", "/t"]);
}

#[test]
fn a_project_with_an_old_kind_opens_with_the_new_one_and_saves_it() {
    let f = Fixture::new("renamed-kind");
    let old = ScratchDir::unborn("engine-renamed-kind-old");
    std::fs::create_dir_all(old.path()).unwrap();
    let file = old.path().join(penumbra_project::FILE_NAME);
    let text = r#"(version: 2, nodes: {
        "/lfo": (kind: "chan.lfo"),
        "/i": (kind: "chan.speed", inputs: {"in": "lfo"}),
    })"#;
    std::fs::write(&file, text).unwrap();
    let r = f.call("project.open", json!({"dir": old.path()}));
    assert_eq!(r["renamed"], json!([{"path": "/i", "from": "chan.speed", "to": "chan.integrator"}]), "{r}");
    assert!(r["note"].as_str().unwrap().contains("new name"));
    let info = f.call("project.info", json!({}));
    assert_eq!(info["broken"], json!([]));
    assert_eq!(info["unsaved"], true, "the file still names the old kind");
    assert_eq!(f.call("node.info", json!({"path": "/i"}))["kind"], "chan.integrator");
    eventually("autosave to write the new name", || {
        std::fs::read_to_string(&file).unwrap().contains(r#""/i": (kind: "chan.integrator""#)
    });
    eventually("the project to count as saved", || f.call("project.info", json!({}))["unsaved"] == false);

    // Commands take the old name too, and say so.
    let r = f.call("node.create", json!({"path": "/j", "kind": "chan.speed"}));
    assert!(r["note"].as_str().unwrap().contains("chan.integrator"), "{r}");
    assert_eq!(f.call("node.info", json!({"path": "/j"}))["kind"], "chan.integrator");
}

#[test]
fn a_component_declares_params_of_its_own() {
    let f = Fixture::new("comp-declares");
    let lib = ScratchDir::unborn("engine-comp-declares-lib");
    f.engine.set_library(Some(lib.to_path_buf()));
    f.call("node.create", json!({"path": "/rd", "kind": "comp.base"}));
    f.call("node.create", json!({"path": "/rd/k", "kind": "chan.constant"}));
    f.call("node.create", json!({"path": "/lfo", "kind": "chan.lfo"}));
    let text = "// @param preset choice(coral|maze|worms) = coral -- the pattern\n\
                @group look\n\
                @param glow float = 1 0..4\n\
                @param oops quaternion\n\
                @expose level = k.value0";
    f.call("node.set", json!({"path": "/rd", "params": {"params": text}}));
    let info = f.call("node.info", json!({"path": "/rd"}));
    let own = info["instance_params"].as_array().cloned().unwrap_or_default();
    let names: Vec<&str> = own.iter().filter_map(|p| p["name"].as_str()).collect();
    assert_eq!(names, ["preset", "glow"], "{info}");
    assert_eq!(own[0]["doc"], "the pattern");
    assert_eq!(own[0]["value"], "coral");
    assert_eq!(own[1]["group"], "look");
    assert_eq!(info["component"]["exposed"][0]["name"], "level", "{info}");
    let errors = info["component"]["errors"].as_array().cloned().unwrap_or_default();
    assert_eq!(errors.len(), 1, "{info}");
    assert!(errors[0].as_str().unwrap().starts_with("line 4: unknown kind `quaternion`"), "{errors:?}");

    // Set, refuse, bind and reset like any param.
    f.call("node.set", json!({"path": "/rd", "params": {"preset": "maze", "glow": 2}}));
    let value = |name: &str| {
        let info = f.call("node.info", json!({"path": "/rd"}));
        let own = info["instance_params"].as_array().cloned().unwrap_or_default();
        own.into_iter().find(|p| p["name"] == name).map(|p| p["value"].clone()).unwrap_or(Json::Null)
    };
    assert_eq!(value("preset"), "maze");
    assert_eq!(value("glow"), 2.0);
    let e = f.fail("node.set", json!({"path": "/rd", "params": {"preset": "spots"}}));
    assert!(e.contains("coral") && e.contains("worms"), "{e}");
    assert!(
        f.fail("node.set", json!({"path": "/rd", "params": {"glow": "bright"}})).contains("`glow` expects")
    );
    f.call("node.bind", json!({"param": "/rd.glow", "from": "/lfo"}));
    let binds = f.call("node.info", json!({"path": "/rd"}))["binds"].clone();
    assert_eq!(binds[0]["param"], "glow", "{binds}");
    assert!(
        f.fail("node.bind", json!({"param": "/rd.nope", "from": "/lfo"})).contains("preset, glow, level")
    );
    f.call("node.unbind", json!({"param": "/rd.glow"}));
    f.call("node.set", json!({"path": "/rd", "params": {"glow": null}}));
    assert_eq!(value("glow"), 1.0);
    f.call("history.undo", json!({}));
    assert_eq!(value("glow"), 2.0, "undo brings the value back");
    let e = f.fail("node.set", json!({"path": "/rd", "params": {"expose": "a = k.value0"}}));
    assert!(e.contains("@expose"), "{e}");

    // Into the library and back: the declarations and the values travel with the component.
    f.call("comp.save", json!({"path": "/rd"}));
    let file = std::fs::read_to_string(lib.path().join("rd.comp.ron")).unwrap();
    assert!(file.contains("\"preset\": \"maze\"") && !file.contains("\"expose\""), "{file}");
    let loaded = f.call("comp.load", json!({"file": "rd"}));
    assert_eq!(loaded["path"], "/rd1");
    let info = f.call("node.info", json!({"path": "/rd1"}));
    assert_eq!(info["instance_params"][0]["value"], "maze", "{info}");
}

#[test]
fn renaming_a_node_in_a_component_keeps_its_exposed_params_and_references() {
    let f = Fixture::new("rename-follows");
    f.call("node.create", json!({"path": "/fx", "kind": "comp.base"}));
    f.call("node.create", json!({"path": "/fx/k", "kind": "chan.constant"}));
    f.call("node.create", json!({"path": "/fx/n", "kind": "tex.noise"}));
    f.call("node.create", json!({"path": "/fx/sel", "kind": "tex.select", "params": {"node": "n"}}));
    f.call("node.create", json!({"path": "/far", "kind": "tex.select", "params": {"node": "/fx/n"}}));
    f.call("node.create", json!({"path": "/fx/m", "kind": "chan.math"}));
    f.call("node.bind", json!({"param": "/fx/m.b", "from": "/fx/k"}));
    f.call(
        "node.set",
        json!({"path": "/fx", "params": {"params": "@param mix float = 0.5 0..1\n@expose level = k.value0  # main\n@expose n.seed"}}),
    );
    let param = |path: &str, name: &str| -> Json {
        let info = f.call("node.info", json!({"path": path}));
        let params = info["params"].as_array().cloned().unwrap_or_default();
        params.into_iter().find(|p| p["name"] == name).map(|p| p["value"].clone()).unwrap_or(Json::Null)
    };

    let r = f.call("node.rename", json!({"path": "/fx/k", "name": "konst"}));
    assert_eq!(r["history"], "new", "{r}");
    f.call("node.rename", json!({"path": "/fx/n", "name": "noise"}));
    assert_eq!(
        param("/fx", "params"),
        "@param mix float = 0.5 0..1\n@expose level = konst.value0  # main\n@expose noise.seed"
    );
    assert_eq!(param("/fx/sel", "node"), "noise");
    assert_eq!(param("/far", "node"), "/fx/noise");
    let binds = f.call("node.info", json!({"path": "/fx/m"}))["binds"].clone();
    assert_eq!(binds[0]["from"], "/fx/konst", "{binds}");
    // The exposed params still act on the inner ones.
    f.call("node.set", json!({"path": "/fx", "params": {"level": 3.0}}));
    assert_eq!(param("/fx/konst", "value0"), 3.0);
    f.call("history.undo", json!({}));

    // One undo step takes back a rename with everything it rewrote.
    f.call("history.undo", json!({}));
    assert_eq!(
        param("/fx", "params"),
        "@param mix float = 0.5 0..1\n@expose level = konst.value0  # main\n@expose n.seed"
    );
    assert_eq!(param("/fx/sel", "node"), "n");
    assert_eq!(param("/far", "node"), "/fx/n");
    f.call("history.undo", json!({}));
    assert_eq!(
        param("/fx", "params"),
        "@param mix float = 0.5 0..1\n@expose level = k.value0  # main\n@expose n.seed"
    );
    let binds = f.call("node.info", json!({"path": "/fx/m"}))["binds"].clone();
    assert_eq!(binds[0]["from"], "/fx/k", "{binds}");
}

#[test]
fn vsyncs_that_pile_up_during_a_slow_pass_cook_once() {
    let f = Fixture::new("vsync-backlog");
    let before = f.engine.on_cook(|st| st.last.pass).unwrap();
    // The cook thread is busy for a while (a slow pass) while an output keeps presenting.
    f.engine.post_cook(|_| std::thread::sleep(Duration::from_millis(300)));
    let t0 = Instant::now();
    for k in 0..100 {
        f.engine.vsync(t0 + Duration::from_secs_f64(f64::from(k) / 60.0));
    }
    // A task sent after them is answered after one pass for all of them, not a hundred.
    let after = f.engine.on_cook(|st| st.last.pass).unwrap();
    assert!(after - before < 5, "{} passes for one backlog", after - before);
}

/// A node whose cook says that it began and then waits until the test lets it end.
struct Held {
    began: std::sync::mpsc::Sender<()>,
    end: Arc<std::sync::Mutex<std::sync::mpsc::Receiver<()>>>,
}

impl penumbra_graph::Operator for Held {
    fn cook(
        &mut self,
        _cx: &penumbra_graph::CookContext<'_>,
    ) -> Result<penumbra_graph::Cooked, penumbra_graph::CookError> {
        self.began.send(()).ok();
        // Ends by itself when the test failed and lets nothing end any more.
        penumbra_core::lock(&self.end).recv_timeout(Duration::from_secs(20)).ok();
        Ok(penumbra_graph::Cooked::Unchanged)
    }
}

#[test]
fn the_outputs_get_their_picture_before_a_slow_thumbnail_or_viewer_cooks() {
    let (began_tx, began) = std::sync::mpsc::channel();
    let (end, end_rx) = std::sync::mpsc::channel();
    let end_rx = Arc::new(std::sync::Mutex::new(end_rx));
    let mut types = penumbra_ops::builtin_types().unwrap();
    let desc =
        penumbra_graph::NodeDesc::new("test.held", "Cooks until the test lets it end").time_dependent();
    let make = move || {
        Box::new(Held { began: began_tx.clone(), end: end_rx.clone() }) as Box<dyn penumbra_graph::Operator>
    };
    types
        .register(penumbra_graph::FnNodeType::new(desc.output("out", penumbra_graph::DataKind::Chan), make))
        .unwrap();
    let f = Fixture::with_types("outputs-first", types);
    f.call("node.create", json!({"path": "/beam", "kind": "out.projector"}));
    f.call("node.create", json!({"path": "/slow", "kind": "test.held"}));
    let net = f.engine.session().doc().snapshot();
    let slow = net.resolve(&"/slow".parse().unwrap()).unwrap();
    for (thumbnails, viewers) in [(vec![slow], Vec::new()), (Vec::new(), vec![slow])] {
        f.engine.set_view(crate::ViewRequest { thumbnails, viewers, ..Default::default() });
        began.recv_timeout(Duration::from_secs(10)).expect("the editor's node cooks");
        // The pass is held up in the editor's node, so nothing of it has reached the editor.
        let (out, view) = (f.engine.output(), f.engine.view());
        assert_eq!(out.pass, view.pass + 1, "the outputs have the picture of this pass already");
        assert_eq!(out.projectors.len(), 1);
        f.engine.set_view(crate::ViewRequest::default());
        end.send(()).unwrap();
        eventually("the pass to end", || f.engine.view().pass > out.pass);
        while began.try_recv().is_ok() {}
    }
}

/// A node whose cook takes more than four frame periods.
struct Heavy;

impl penumbra_graph::Operator for Heavy {
    fn cook(
        &mut self,
        _cx: &penumbra_graph::CookContext<'_>,
    ) -> Result<penumbra_graph::Cooked, penumbra_graph::CookError> {
        std::thread::sleep(Duration::from_millis(70));
        Ok(penumbra_graph::Cooked::Unchanged)
    }
}

#[test]
fn the_show_clock_keeps_wall_time_while_every_pass_is_far_too_long() {
    let mut types = penumbra_ops::builtin_types().unwrap();
    let desc = penumbra_graph::NodeDesc::new("test.heavy", "Takes 70 ms").time_dependent();
    let desc = desc.output("out", penumbra_graph::DataKind::Chan);
    types.register(penumbra_graph::FnNodeType::new(desc, || Box::new(Heavy) as _)).unwrap();
    let f = Fixture::with_types("late-clock", types);
    f.call("node.create", json!({"path": "/heavy", "kind": "test.heavy"}));
    f.call("node.watch", json!({"path": "/heavy"}));
    // Between two passes, with everything that has arrived answered.
    let clock = || f.engine.on_cook(|st| (st.clock.now().frame, Instant::now())).unwrap();
    std::thread::sleep(Duration::from_millis(200));
    let (frame, at) = clock();
    std::thread::sleep(Duration::from_secs(2));
    let (later, then) = clock();
    let (counted, passed) = ((later - frame) as f64, then.duration_since(at).as_secs_f64() * 60.0);
    // Either reading is behind by the pass before it at most.
    assert!((counted - passed).abs() < 15.0, "{counted} frames in {passed:.1} periods");
}

#[test]
fn the_clock_does_not_count_the_time_before_play_or_a_seek() {
    let f = Fixture::new("clock-resume");
    // The cook thread is busy for 60 frames, and meanwhile somebody presses Play or seeks.
    let busy = || f.engine.post_cook(|_| std::thread::sleep(Duration::from_secs(1)));
    let frame = || f.engine.on_cook(|st| st.clock.now().frame).unwrap();
    f.call("cook.play", json!({"playing": false}));
    let before = frame();
    busy();
    std::thread::sleep(Duration::from_millis(100));
    f.engine.play(true);
    // The first answer comes before the pass, the second one after it.
    frame();
    let after = frame();
    assert!((before..before + 30).contains(&after), "{before} to {after}");

    busy();
    std::thread::sleep(Duration::from_millis(100));
    f.engine.seek(5000);
    frame();
    let after = frame();
    assert!((5000..5030).contains(&after), "{after}");
}

#[test]
fn the_ticker_rests_while_real_vsyncs_arrive() {
    let f = Fixture::new("ticker-park");
    assert!(f.engine.ticking(), "no output: the ticker paces");
    // Vsyncs at the show rate, as an output sends them, each followed by a task that waits for
    // the loop. On a busy machine a vsync can reach the loop later than the few periods after
    // which the ticker resumes, so the ticker may be seen ticking a few times before it rests.
    let until = Instant::now() + Duration::from_secs(5);
    let mut rested = false;
    while !rested && Instant::now() < until {
        f.engine.vsync(Instant::now());
        f.engine.on_cook(|_| ()).unwrap();
        rested = !f.engine.ticking();
        std::thread::sleep(Duration::from_millis(16));
    }
    assert!(rested, "real vsyncs pace: the ticker rests");
    // Three periods without one and the ticker takes over again.
    let until = Instant::now() + Duration::from_secs(2);
    while !f.engine.ticking() && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(f.engine.ticking(), "the vsyncs stopped: the ticker paces again");
}

#[test]
fn save_a_copy_and_reopen_a_project_afresh() {
    let f = Fixture::new("copy-a");
    let target = ScratchDir::unborn("engine-copy-b");
    let elsewhere = ScratchDir::unborn("engine-copy-c");
    let dir = f.engine.session().dir().to_path_buf();
    f.call("node.create", json!({"path": "/lfo", "kind": "chan.lfo"}));
    std::fs::write(dir.join("look.wgsl"), "// a shader").unwrap();
    std::fs::create_dir_all(dir.join("state")).unwrap();
    std::fs::write(dir.join("state").join("latest.pnstate"), "latest").unwrap();
    std::fs::write(dir.join("state").join("previous.pnstate"), "previous").unwrap();

    // A folder that holds something, and one inside the project, are refused.
    assert!(f.fail("project.save_as", json!({"dir": dir})).contains("not empty"));
    assert!(f.fail("project.save_as", json!({"dir": dir.join("sub")})).contains("inside"));
    assert_eq!(f.engine.generation(), 0);

    let r = f.call("project.save_as", json!({"dir": target.path()}));
    assert_eq!(r["switched"], true);
    assert_eq!(f.engine.generation(), 1);
    assert!(crate::projects::same_dir(f.engine.session().dir(), target.path()));
    assert!(
        std::fs::read_to_string(target.path().join(penumbra_project::FILE_NAME)).unwrap().contains("/lfo")
    );
    assert!(target.path().join("look.wgsl").is_file());
    assert_eq!(
        std::fs::read_to_string(target.path().join("state").join("latest.pnstate")).unwrap(),
        "latest"
    );
    assert!(!target.path().join("state").join("previous.pnstate").exists());
    assert_eq!(f.call("node.list", json!({}))["nodes"][0]["path"], "/lfo");

    // Reopening the open project afresh: the folder is rewritten after the project closed, so
    // what was written on the way out does not come back.
    f.call("node.create", json!({"path": "/n", "kind": "chan.noise"}));
    let opened = crate::projects::open_fresh(&f.engine, target.path(), crate::engine::Unsaved::Refuse, |d| {
        assert!(std::fs::read_to_string(d.join(penumbra_project::FILE_NAME)).unwrap().contains("/n"));
        std::fs::write(d.join(penumbra_project::FILE_NAME), "(version: 1)")
            .map_err(|e| penumbra_core::Error::new(e.to_string()))?;
        Ok(Content::default())
    })
    .unwrap();
    assert!(opened.switched);
    assert_eq!(f.engine.generation(), 2);
    assert_eq!(f.call("node.list", json!({}))["nodes"], json!([]));

    // When making the new one fails, the old project runs on.
    f.call("node.create", json!({"path": "/m", "kind": "chan.noise"}));
    let failed =
        crate::projects::open_fresh(&f.engine, elsewhere.path(), crate::engine::Unsaved::Refuse, |_| {
            Err(penumbra_core::Error::new("no"))
        });
    assert!(failed.is_err());
    assert!(crate::projects::same_dir(f.engine.session().dir(), target.path()));
    assert_eq!(f.engine.generation(), 2);
    f.call("node.watch", json!({"path": "/m"}));
    eventually("/m to cook", || {
        f.call("node.info", json!({"path": "/m"}))["status"]["cooks"].as_u64().unwrap_or(0) > 2
    });
}

#[test]
fn trace_a_mask_into_shapes() {
    let f = Fixture::new("trace");
    let Some(gpu) = crate::testing::gpu() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    // The mask of a rectangle and an ellipse, traced into a second node of the same size.
    f.call(
        "node.create",
        json!({"path": "/src", "kind": "tex.shapes", "params": {"width": 64, "height": 48,
            "shapes": "a rect 0.25,0.25 0.5,0.25\nb ellipse 0.1,0.6 0.3,0.3\n"}}),
    );
    f.call(
        "node.create",
        json!({"path": "/t", "kind": "tex.shapes", "params": {"width": 64, "height": 48,
            "shapes": "# drawn by hand\nkeep rect 0,0 0.1,0.1\n"}}),
    );
    let r = f.call("shapes.trace", json!({"path": "/t", "from": "src", "tag": "book"}));
    assert_eq!(r["shapes"], 2, "{r}");
    // The mask is transparent outside the shapes.
    assert_eq!(r["channel"], "alpha", "{r}");
    let text = |f: &Fixture| {
        let info = f.call("node.info", json!({"path": "/t"}));
        let param =
            info["params"].as_array().unwrap().iter().find(|p| p["name"] == "shapes").unwrap().clone();
        param["value"].as_str().unwrap().to_string()
    };
    let traced = penumbra_ops::shapes::parse(&text(&f)).unwrap();
    assert_eq!(traced.len(), 3);
    assert!(text(&f).starts_with("# drawn by hand\nkeep rect"));
    // The rectangle comes back where it was, in the same surface coordinates.
    let b = traced[1].geom.bounds();
    let want = [0.25, 0.25, 0.5, 0.25];
    assert!(b.iter().zip(want).all(|(a, e)| (a - e).abs() < 0.02), "{b:?}");
    assert_eq!(traced[1].geom.kind(), "poly");
    let e = traced[2].geom.bounds();
    assert!(e.iter().zip([0.1, 0.6, 0.3, 0.3]).all(|(a, w)| (a - w).abs() < 0.03), "{e:?}");

    // Again: the lines with the tag are replaced, not added to; with append they are added.
    f.call("shapes.trace", json!({"path": "/t", "from": "/src", "tag": "book"}));
    assert_eq!(penumbra_ops::shapes::parse(&text(&f)).unwrap().len(), 3);
    let r = f.call("shapes.trace", json!({"path": "/t", "from": "/src", "tag": "book", "append": true}));
    assert_eq!(r["replaced"], 0);
    assert_eq!(penumbra_ops::shapes::parse(&text(&f)).unwrap().len(), 5);
    // One undo step each.
    f.call("history.undo", json!({}));
    assert_eq!(penumbra_ops::shapes::parse(&text(&f)).unwrap().len(), 3);

    // The id output as a label picture: one shape per id, even where shapes touch.
    f.call(
        "node.set",
        json!({"path": "/src", "params": {"shapes": "a rect 0,0 0.5,1\nb rect 0.5,0 0.5,1\n"}}),
    );
    let r = f.call("shapes.trace", json!({"path": "/t", "from": "/src", "output": "mask", "tag": "half"}));
    assert_eq!(r["shapes"], 1, "{r}");
    let r = f.call(
        "shapes.trace",
        json!({"path": "/t", "from": "/src", "output": "id", "channel": "red", "labels": true, "tag": "half"}),
    );
    // Id 0 is the background of a label picture, so only the second half.
    assert_eq!(r["shapes"], 1, "{r}");
    assert_eq!(r["replaced"], 1, "{r}");

    assert!(f.fail("shapes.trace", json!({"path": "/src", "from": "/t", "tag": "2x"})).contains("tag"));
    assert!(f.fail("shapes.trace", json!({"path": "/t", "from": "/nope"})).contains("no node"));
    assert!(f.fail("shapes.trace", json!({"path": "/t", "from": "/t", "channel": "hue"})).contains("one of"));
    f.call("node.create", json!({"path": "/l", "kind": "chan.lfo"}));
    assert!(f.fail("shapes.trace", json!({"path": "/l", "from": "/t"})).contains("not a tex.shapes"));
}

/// The traced shapes of a `tex.shapes` (rows of its table with the tag), or `None` while it has
/// none to give.
fn traced_rows(f: &Fixture, path: &str, tag: &str) -> Option<usize> {
    let r = f.registry.dispatch("table.read", &json!({"path": path}));
    let rows = r["result"]["rows"].as_array()?;
    Some(rows.iter().skip(1).filter(|row| row[1] == tag).count())
}

#[test]
fn live_traced_shapes_survive_a_rewritten_project_file_and_a_restart() {
    let Some(first) = warp() else { return };
    let f = Fixture::new("trace_live");
    f.engine.attach_gpu(first).unwrap();
    f.call(
        "node.create",
        json!({"path": "/src", "kind": "tex.shapes", "params": {"width": 64, "height": 48,
            "shapes": "a rect 0.25,0.25 0.5,0.25\nb ellipse 0.1,0.6 0.3,0.3\n"}}),
    );
    f.call("node.create", json!({"path": "/t", "kind": "tex.shapes", "params": {"width": 64, "height": 48}}));
    let r = f.call(
        "shapes.trace",
        json!({"path": "/t", "from": "src", "output": "mask", "live": true,
        "channel": "alpha", "min_area": 4, "tag": "face"}),
    );
    assert_eq!((r["shapes"].as_u64(), r["live"].as_bool()), (Some(2), Some(true)), "{r}");
    let info = f.call("node.info", json!({"path": "/t"}));
    assert_eq!(info["inputs"][1]["from"], "/src", "{info}");
    let param = |info: &Json, name: &str| {
        info["params"].as_array().unwrap().iter().find(|p| p["name"] == name).map(|p| p["value"].clone())
    };
    // Nothing is written into the text; the options are params.
    assert_eq!(param(&info, "shapes"), Some(json!("")));
    assert_eq!(param(&info, "trace_tag"), Some(json!("face")));
    assert_eq!(param(&info, "trace_min_area"), Some(json!(4.0)));
    assert!(
        f.fail("shapes.trace", json!({"path": "/t", "from": "src", "live": true, "append": true}))
            .contains("append")
    );

    // A script writes the project file anew: the traced node is only its kind, params and the
    // connection. The merged node traces by itself, with the new params.
    let script = r#"(
    version: 2,
    nodes: {
        "/src": (kind: "tex.shapes", params: {"width": 64, "height": 48, "shapes": "a rect 0.25,0.25 0.5,0.25\nb ellipse 0.1,0.6 0.3,0.3\nc rect 0.8,0.1 0.1,0.1\n"}),
        "/t": (kind: "tex.shapes", params: {"width": 64, "height": 48, "trace_tag": "piece", "trace_channel": "alpha", "trace_min_area": 4}, inputs: {"trace": "src:mask"}),
    },
)
"#;
    eventually("autosave", || f.file().contains("trace_tag"));
    std::fs::write(f.engine.session().file(), script).unwrap();
    eventually("the merged node to trace", || traced_rows(&f, "/t", "piece") == Some(3));
    assert_eq!(traced_rows(&f, "/t", "face"), Some(0));
    // A changed picture is traced again.
    f.call("node.set", json!({"path": "/src", "params": {"shapes": "a rect 0.25,0.25 0.5,0.25\n"}}));
    eventually("the trace of the changed picture", || traced_rows(&f, "/t", "piece") == Some(1));
    // Unwired, the traced shapes are gone; the node's own shapes stay.
    f.call("node.set", json!({"path": "/t", "params": {"shapes": "own rect 0,0 0.1,0.1\n"}}));
    f.call("node.disconnect", json!({"to": "/t", "input": "trace"}));
    assert_eq!(traced_rows(&f, "/t", "piece"), Some(0));
    assert_eq!(traced_rows(&f, "/t", "own"), Some(1));

    // A restart: a fresh engine on the file the script wrote traces again with no command.
    f.engine.shutdown();
    std::fs::write(f.engine.session().file(), script).unwrap();
    let types = Arc::new(penumbra_ops::builtin_types().unwrap());
    let session = Arc::new(Session::open(f._dir.path(), types, &Content::default()).unwrap());
    let engine = Engine::start(session).unwrap();
    let Some(second) = warp() else { return };
    engine.attach_gpu(second).unwrap();
    let again = Fixture {
        registry: crate::engine_registry(&engine),
        engine,
        _dir: ScratchDir::unborn("engine-trace_live_again"),
    };
    eventually("the reopened node to trace", || traced_rows(&again, "/t", "piece") == Some(3));
}

#[test]
fn decode_a_scan_from_pictures_in_a_folder() {
    let f = Fixture::new("scan");
    assert_eq!(f.call("scan.patterns", json!({}))["count"], 54);
    let r = f.call("scan.patterns", json!({"coding": "gray"}));
    assert_eq!(r["count"], 46);
    assert_eq!(r["patterns"][3], "column 0 inverse");
    // A camera seeing a 40 x 24 projector at twice its size, shifted by (6, 4) camera pixels, in
    // a 96 x 64 picture: grey 0.1 where the projector does not reach.
    let (pw, ph) = (40u32, 24u32);
    let patterns = penumbra_calib::scan::Patterns::new(pw, ph).unwrap();
    let frames = f.engine.session().dir().join("captures");
    std::fs::create_dir_all(&frames).unwrap();
    for k in 0..patterns.count() {
        let p = patterns.get(k).unwrap();
        let mut rgba = Vec::new();
        for y in 0..64u32 {
            for x in 0..96u32 {
                let (u, v) = ((x as i64 - 6) / 2, (y as i64 - 4) / 2);
                let inside = x >= 6 && y >= 4 && u < pw as i64 && v < ph as i64;
                let lit = inside && patterns.lit(p, u as u32, v as u32);
                let c = if lit { 200 } else { 60 };
                rgba.extend([c, c, c, 255]);
            }
        }
        let png = penumbra_gpu::encode_png_rgba8(96, 64, rgba).unwrap();
        // Numbered without padding: the sort must take 10 after 9.
        std::fs::write(frames.join(format!("shot{k}.png")), png).unwrap();
    }
    // No record in the folder: the number of pictures says plain Gray code, as scans from before
    // the record are.
    let r = f.call("scan.decode", json!({"frames": "captures", "projector": [pw, ph], "fill": 4}));
    assert_eq!(r["camera"], json!([96, 64]), "{r}");
    assert_eq!((&r["coding"], &r["coding_from"]), (&json!("gray"), &json!("picture count")), "{r}");
    assert_eq!(r["camera_pixels"]["valid"], 80 * 48, "{r}");
    assert_eq!(r["camera_pixels"]["dark"], 96 * 64 - 80 * 48, "{r}");
    assert_eq!(r["projector_pixels"]["measured"], pw * ph, "{r}");
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    // The maps read back as tex.image_file would: camera pixel (6, 4) sees projector pixel 0, 0.
    let map = penumbra_gpu::image::decode_file(&frames.join("decoded/cam_to_proj.exr"), 8192).unwrap();
    let at = |x: usize, y: usize, c: usize| map.rgba[(y * 96 + x) * 4 + c].to_f32();
    assert!((at(6, 4, 0) - 0.5 / pw as f32).abs() < 1e-3 && (at(6, 4, 1) - 0.5 / ph as f32).abs() < 1e-3);
    assert_eq!(at(0, 0, 0), -1.0);
    let inv = penumbra_gpu::image::decode_file(&frames.join("decoded/proj_to_cam.exr"), 8192).unwrap();
    assert_eq!((inv.width, inv.height), (pw, ph));
    // Projector pixel 0, 0 is camera pixels 6..8 x 4..6: centre (7, 5).
    assert!((inv.rgba[0].to_f32() - 7.0 / 96.0).abs() < 1e-3, "{}", inv.rgba[0]);
    assert!(frames.join("decoded/scene.png").exists() && frames.join("decoded/quality.png").exists());

    // A picture missing, one of another size, hostile arguments.
    std::fs::remove_file(frames.join("shot23.png")).unwrap();
    assert!(
        f.fail("scan.decode", json!({"frames": "captures", "projector": [pw, ph]})).contains("23 picture")
    );
    let small = penumbra_gpu::encode_png_rgba8(4, 4, vec![0; 64]).unwrap();
    std::fs::write(frames.join("shot23.png"), small).unwrap();
    assert!(f.fail("scan.decode", json!({"frames": "captures", "projector": [pw, ph]})).contains("4 x 4"));
    assert!(f.fail("scan.decode", json!({"frames": "nowhere"})).contains("nowhere"));
    assert!(f.fail("scan.decode", json!({"frames": "captures", "projector": [0, 5]})).contains("projector"));
    assert!(f.fail("scan.decode", json!({"frames": "captures", "fill": 100000})).contains("fill"));
    let e = f.fail("scan.decode", json!({"frames": "captures", "options": {"min_contrast": 7}}));
    assert!(e.contains("min_contrast"), "{e}");
}

#[test]
fn decode_a_gray_phase_scan_to_a_fraction_of_a_pixel() {
    let f = Fixture::new("scan_phase");
    let r = f.call("scan.patterns", json!({"projector": [64, 32], "coding": "gray_phase"}));
    assert_eq!((r["count"].as_u64(), r["coding"].as_str()), (Some(32), Some("gray_phase")), "{r}");
    assert_eq!(r["patterns"][16], "column sine 0", "{r}");
    assert!(f.fail("scan.patterns", json!({"coding": "gray", "steps": 4})).contains("`steps`"));
    // A camera seeing a 64 x 32 projector at twice its size, shifted by (6, 4) camera pixels;
    // the sines written as light (sRGB-encoded 8-bit, as a camera's PNG).
    let (pw, ph) = (64u32, 32u32);
    let patterns =
        penumbra_calib::scan::Patterns::with_coding(pw, ph, penumbra_calib::scan::Coding::gray_phase())
            .unwrap();
    let frames = f.engine.session().dir().join("captures");
    std::fs::create_dir_all(&frames).unwrap();
    let linear = |c: f32| ((c / 255.0 + 0.055) / 1.055).powf(2.4);
    let code = |l: f32| {
        let e = if l <= 0.0031308 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        (e * 255.0).round().clamp(0.0, 255.0) as u8
    };
    let (dark, bright) = (linear(60.0), linear(200.0));
    let (cw, ch) = (140u32, 76u32);
    for k in 0..patterns.count() {
        let p = patterns.get(k).unwrap();
        let mut rgba = Vec::new();
        for y in 0..ch {
            for x in 0..cw {
                let (u, v) = ((x as i64 - 6) / 2, (y as i64 - 4) / 2);
                let inside = x >= 6 && y >= 4 && u < pw as i64 && v < ph as i64;
                let light = if inside { patterns.light(p, u as u32, v as u32) } else { 0.0 };
                let c = code(dark + (bright - dark) * light);
                rgba.extend([c, c, c, 255]);
            }
        }
        let png = penumbra_gpu::encode_png_rgba8(cw, ch, rgba).unwrap();
        std::fs::write(frames.join(format!("{k:02}.png")), png).unwrap();
    }
    // Plain Gray code expects another number of pictures; without a coding the number tells.
    let e = f.fail("scan.decode", json!({"frames": "captures", "projector": [pw, ph], "coding": "gray"}));
    assert!(e.contains("picture"), "{e}");
    let r = f.call("scan.decode", json!({"frames": "captures", "projector": [pw, ph], "out": "counted"}));
    assert_eq!((&r["coding"], &r["coding_from"]), (&json!("gray_phase"), &json!("picture count")), "{r}");
    let r = f.call(
        "scan.decode",
        json!({"frames": "captures", "projector": [pw, ph], "coding": "gray_phase", "fill": 4}),
    );
    assert_eq!(r["coding"], "gray_phase", "{r}");
    assert_eq!(r["camera_pixels"]["valid"], 128 * 64, "{r}");
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    assert!(r["sine_amplitude"][0].as_f64().unwrap() > 0.9, "{r}");
    // Every camera pixel lands on its projector pixel's centre to a few hundredths of a pixel.
    let map = penumbra_gpu::image::decode_file(&frames.join("decoded/cam_to_proj.exr"), 8192).unwrap();
    let mut worst = 0.0f32;
    for y in 4..68usize {
        for x in 6..134usize {
            let at = |c: usize| map.rgba[(y * cw as usize + x) * 4 + c].to_f32();
            let want = [((x - 6) / 2) as f32 + 0.5, ((y - 4) / 2) as f32 + 0.5];
            worst = worst.max((at(0) * pw as f32 - want[0]).abs()).max((at(1) * ph as f32 - want[1]).abs());
        }
    }
    assert!(worst < 0.05, "{worst}");
}

#[test]
fn objects_and_blend_from_decoded_scans() {
    let f = Fixture::new("scan_objects");
    let dir = f.engine.session().dir().to_path_buf();
    // One 64 x 48 projector seen 1:1 by a 160 x 48 camera; with the objects, a 24 x 20 box
    // shows 40 camera pixels further right.
    let (pw, ph, cw, ch) = (64usize, 48usize, 160usize, 48usize);
    let in_box = |x: usize, y: usize| (20..44).contains(&x) && (10..30).contains(&y);
    let write_scan = |name: &str, objects: bool| {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let mut p2c = Vec::new();
        for y in 0..ph {
            for x in 0..pw {
                let shift = if objects && in_box(x, y) { 40.0 } else { 0.0 };
                p2c.push([(x as f32 + 0.5 + shift) / cw as f32, (y as f32 + 0.5) / ch as f32, 1.0, 1.0]);
            }
        }
        let mut c2p = Vec::new();
        for y in 0..ch {
            for x in 0..cw {
                c2p.push(if x < pw {
                    [(x as f32 + 0.5) / pw as f32, (y as f32 + 0.5) / ph as f32, 1.0, 1.0]
                } else {
                    [-1.0, -1.0, 0.0, 1.0]
                });
            }
        }
        let exr = |w: usize, h: usize, d: &[[f32; 4]]| {
            penumbra_gpu::image::encode_exr_rgba32f(w as u32, h as u32, d).unwrap()
        };
        std::fs::write(folder.join("proj_to_cam.exr"), exr(pw, ph, &p2c)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(cw, ch, &c2p)).unwrap();
    };
    write_scan("wall", false);
    write_scan("with", true);
    let r =
        f.call("scan.objects", json!({"projectors": [{"reference": "wall", "scan": "with"}], "out": "obj"}));
    assert_eq!(r["objects"].as_array().unwrap().len(), 1, "{r}");
    let px = r["projectors"][0]["pixels"][0].as_u64().unwrap();
    assert!((400..=480).contains(&px), "{r}");
    let labels = penumbra_gpu::image::decode_file_raw(&dir.join("obj/labels_0.png"), 8192, 1 << 24).unwrap();
    assert_eq!(labels.rgba[20 * pw + 32][0] * labels.scale, 1.0);
    assert_eq!(labels.rgba[5 * pw + 5][0], 0.0);
    let cam =
        penumbra_gpu::image::decode_file_raw(&dir.join("obj/objects_camera.png"), 8192, 1 << 24).unwrap();
    assert_eq!((cam.width, cam.height), (cw as u32, ch as u32));
    assert_eq!(cam.rgba[20 * cw + 72][0] * cam.scale, 1.0, "the box in camera space");
    assert!(dir.join("obj/parts_0.png").exists() && dir.join("obj/objects_camera_view.png").exists());

    let r = f.call("scan.blend", json!({"scans": ["with"], "masks": ["obj/labels_0.png"], "out": "obj"}));
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    // Read as tex.image_file reads it: the weight itself, 1 on the box, 0 outside.
    let w = penumbra_gpu::image::decode_file(&dir.join("obj/weight_0.png"), 8192).unwrap();
    assert!((w.rgba[(20 * pw + 32) * 4].to_f32() - 1.0).abs() < 1e-3);
    assert_eq!(w.rgba[(5 * pw + 5) * 4].to_f32(), 0.0);
    let m = penumbra_gpu::image::decode_file_raw(&dir.join("obj/proj_to_cam_smooth_0.exr"), 8192, 1 << 24)
        .unwrap();
    // Within half a camera pixel (near its edge, a part pulls its positions inwards a little).
    assert!(
        (m.rgba[20 * pw + 32][0] - 72.5 / cw as f32).abs() < 0.5 / cw as f32,
        "{:?}",
        m.rgba[20 * pw + 32]
    );

    assert!(f.fail("scan.blend", json!({"scans": ["with"], "masks": []})).contains("masks"));
    assert!(f.fail("scan.blend", json!({"scans": ["nowhere"]})).contains("nowhere"));
    assert!(f.fail("scan.blend", json!({"scans": ["with"], "ramp": -1})).contains("ramp"));
    assert!(f.fail("scan.objects", json!({"projectors": []})).contains("projectors"));
    let e = f.fail(
        "scan.objects",
        json!({"projectors": [{"reference": "wall", "scan": "with"}], "threshold": "x"}),
    );
    assert!(e.contains("f32"), "{e}");
    let e = f.fail(
        "scan.objects",
        json!({"projectors": [{"reference": "wall", "scan": "with"}], "threshold": -1}),
    );
    assert!(e.contains("threshold"), "{e}");
}

#[test]
fn scene_planes_top_and_heights_from_two_scans() {
    use penumbra_calib::synthetic::{BOX, Room};
    let f = Fixture::new("scan_scene");
    let dir = f.engine.session().dir().to_path_buf();
    // A crate on the floor in front of a wall, a ball on it, two projectors left and right of the
    // camera, everything ray cast.
    let room = Room::default();
    let exr = |m: &penumbra_calib::objects::Map| {
        penumbra_gpu::image::encode_exr_rgba32f(m.width as u32, m.height as u32, &m.rgba).unwrap()
    };
    for (p, name) in ["a", "b"].iter().enumerate() {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr(&room.to_camera(p).0)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(&room.from_camera(p))).unwrap();
    }
    let r = f.call("scan.scene", json!({"scans": ["a", "b"], "min_object": 500}));
    if let Ok(to) = std::env::var("PENUMBRA_DUMP") {
        for file in ["scene_view.png", "scene_0.png", "scene_1.png"] {
            std::fs::copy(dir.join("scene").join(file), PathBuf::from(&to).join(file)).unwrap();
        }
    }
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    // Wall, top, front, floor: numbered top of the camera picture first, alike in both.
    let planes = r["planes"].as_array().unwrap();
    assert_eq!(planes.len(), 4, "{r}");
    assert!(planes.iter().all(|p| p["seen_by"] == json!([0, 1])), "{r}");
    assert_eq!(r["support"]["plane"], 2, "{r}");
    assert_eq!(r["objects"].as_array().unwrap().len(), 1, "{r}");
    // The top's corners where the camera sees them.
    let corners = r["rectified"][0]["corners"].as_array().unwrap();
    for (k, (u, v)) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().enumerate() {
        let want = room.camera_point(room.top_point(0, *u, *v)).unwrap();
        let got = [corners[k][0].as_f64().unwrap(), corners[k][1].as_f64().unwrap()];
        assert!((got[0] - want[0]).hypot(got[1] - want[1]) < 1.5, "corner {k}: {got:?} vs {want:?}");
    }
    // Projector 0's pixel on the top's middle: its u and v.
    let uv = penumbra_gpu::image::decode_file_raw(&dir.join("scene/uv_2_0.exr"), 8192, 1 << 24).unwrap();
    let (pw, _) = room.projector;
    let (map, truth) = room.to_camera(0);
    let mut checked = 0;
    for (i, t) in truth.iter().enumerate() {
        let Some((penumbra_calib::synthetic::Surface::Top, pt)) = t else { continue };
        let px = uv.rgba[i];
        if px[2] < 1.0 {
            continue;
        }
        let want = [(pt[0] - BOX[0][0]) / 6.0, (BOX[2][1] - pt[2]) / 4.0];
        assert!(
            (f64::from(px[0]) - want[0]).abs() < 0.02 && (f64::from(px[1]) - want[1]).abs() < 0.03,
            "{i}: {px:?} vs {want:?}"
        );
        checked += 1;
    }
    assert!(checked > 1000, "{checked} top pixels with u and v");
    let _ = (map, pw);
    // Plane data per face: projector 0's plane fit of the top takes its pixels to where the
    // camera sees them, and back.
    let rows = |j: &Json| {
        let r: Vec<Vec<f64>> = serde_json::from_value(j.clone()).unwrap();
        penumbra_calib::Homography::from_rows([
            [r[0][0], r[0][1], r[0][2]],
            [r[1][0], r[1][1], r[1][2]],
            [r[2][0], r[2][1], r[2][2]],
        ])
    };
    assert!(r["coordinates"].as_str().unwrap().contains("camera px"), "{r}");
    let top = &r["planes"][1];
    let to_camera = rows(&top["projector_to_camera"][0]);
    let from_camera = rows(&top["camera_to_projector"][0]);
    let mut errors = Vec::new();
    for (i, t) in truth.iter().enumerate() {
        let Some((penumbra_calib::synthetic::Surface::Top, pt)) = t else { continue };
        let at = [(i % pw) as f64 + 0.5, (i / pw) as f64 + 0.5];
        let (Some(c), Some(want)) = (to_camera.apply(at), room.camera_point(*pt)) else { continue };
        errors.push((c[0] - want[0]).hypot(c[1] - want[1]));
        let back = from_camera.apply(c).unwrap();
        assert!((back[0] - at[0]).hypot(back[1] - at[1]) < 1e-6, "{at:?} {back:?}");
    }
    errors.sort_by(f64::total_cmp);
    assert!(errors.len() > 1000 && errors[errors.len() / 2] < 0.5, "{}", errors[errors.len() / 2]);
    // The rectified top: uv to camera and to the projectors, and its normal.
    let face = &r["rectified"][0];
    let middle = rows(&face["uv_to_camera"]).apply([0.5, 0.5]).unwrap();
    let want = room.camera_point(room.top_point(0, 0.5, 0.5)).unwrap();
    // As close as the corners it comes from (within 1.5 px each).
    assert!((middle[0] - want[0]).hypot(middle[1] - want[1]) < 2.5, "{middle:?} vs {want:?}");
    let in_projector = rows(&face["uv_to_projector"][0]).apply([0.5, 0.5]).unwrap();
    let back = to_camera.apply(in_projector).unwrap();
    assert!((back[0] - middle[0]).hypot(back[1] - middle[1]) < 1e-6, "{back:?} vs {middle:?}");
    // The camera only tilts down at the crate, so the top's corners tell the focal length only
    // with its aspect (60:40).
    assert_eq!(face["normal"]["focal_from"], "told by the rectified faces' corners and aspects", "{r}");
    let told = face["normal"]["focal_px"].as_f64().unwrap();
    assert!((told - room.focal).abs() < 20.0, "{told}");
    // The top's normal is up in the room; in the camera's frame (x right, y down, z forward):
    let (fw, up) = {
        let f = [room.target[0] - room.eye[0], room.target[1] - room.eye[1], room.target[2] - room.eye[2]];
        let l = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt();
        (f.map(|v| v / l), [0.0, 1.0, 0.0])
    };
    let right = {
        let c = [up[1] * fw[2] - up[2] * fw[1], up[2] * fw[0] - up[0] * fw[2], up[0] * fw[1] - up[1] * fw[0]];
        let l = (c[0] * c[0] + c[1] * c[1] + c[2] * c[2]).sqrt();
        c.map(|v| v / l)
    };
    let down = [
        right[1] * fw[2] - right[2] * fw[1],
        right[2] * fw[0] - right[0] * fw[2],
        right[0] * fw[1] - right[1] * fw[0],
    ];
    let in_camera = |n: [f64; 3]| {
        let dot = |a: [f64; 3]| a[0] * n[0] + a[1] * n[1] + a[2] * n[2];
        [dot(right), dot(down), dot(fw)]
    };
    let angle = |got: &Json, want: [f64; 3]| {
        let g: Vec<f64> = serde_json::from_value(got.clone()).unwrap();
        let cos = g[0] * want[0] + g[1] * want[1] + g[2] * want[2];
        cos.clamp(-1.0, 1.0).acos().to_degrees()
    };
    let off = angle(&face["normal"]["camera"], in_camera(up));
    assert!(off < 2.0, "{off} degrees: {}", face["normal"]);
    let r = f.call("scan.scene", json!({"scans": ["a", "b"], "min_object": 500, "focal": room.focal}));
    let face = &r["rectified"][0];
    assert_eq!(face["normal"]["focal_from"], "given", "{r}");
    let off = angle(&face["normal"]["camera"], in_camera(up));
    assert!(off < 2.0, "{off} degrees: {}", face["normal"]);
    assert!(f.fail("scan.scene", json!({"scans": ["a"], "focal": -1})).contains("focal"));
    // Heights: the ball's top high, its rim on the crate low; mask on the ball.
    let p0 = &r["projectors"][0]["heights"];
    assert_eq!(p0["sign"]["heuristic"]["by"], "planes below", "{r}");
    assert!(r["projectors"][1]["heights"]["to_first"]["correlation"].as_f64().unwrap() > 0.95, "{r}");
    let h = penumbra_gpu::image::decode_file_raw(&dir.join("scene/height_0.exr"), 8192, 1 << 24).unwrap();
    let m = penumbra_gpu::image::decode_file_raw(&dir.join("scene/mask_0.png"), 8192, 1 << 24).unwrap();
    let (mut hi, mut lo) = (Vec::new(), Vec::new());
    for (i, t) in truth.iter().enumerate() {
        if let Some((penumbra_calib::synthetic::Surface::Ball, pt)) = t
            && m.rgba[i][0] > 0.5
        {
            let above = pt[1] - BOX[1][1];
            if above > 2.6 {
                hi.push(h.rgba[i][0]);
            } else if above < 1.0 {
                lo.push(h.rgba[i][0]);
            }
        }
    }
    let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len().max(1) as f32;
    assert!(
        !hi.is_empty() && !lo.is_empty() && mean(&hi) > 0.8 && mean(&lo) < 0.4,
        "{} {}",
        mean(&hi),
        mean(&lo)
    );
    for file in [
        "planes_0.png",
        "labels_1.png",
        "planes_camera.png",
        "objects_camera.png",
        "uv_2_camera.exr",
        "height_camera.exr",
        "scene_view.png",
        "scene.json",
    ] {
        assert!(dir.join("scene").join(file).exists(), "{file}");
    }

    assert!(f.fail("scan.scene", json!({"scans": []})).contains("scans"));
    assert!(f.fail("scan.scene", json!({"scans": ["a"], "tolerance": 0})).contains("tolerance"));
    assert!(
        f.fail("scan.scene", json!({"scans": ["a"], "rectify": [{"plane": 1, "aspect": [60, -1]}]}))
            .contains("aspect")
    );
    assert!(
        f.fail("scan.scene", json!({"scans": ["a"], "rectify": [{"plane": 99, "aspect": [60, 40]}]}))
            .contains("99")
    );
    assert!(f.fail("scan.scene", json!({"scans": ["a"], "support": 9})).contains("support"));
}

#[test]
fn regions_group_faces_by_pixel_and_switch_the_floor_off() {
    use penumbra_calib::synthetic::Room;
    let f = Fixture::new("scan_regions");
    let dir = f.engine.session().dir().to_path_buf();
    let room = Room::default();
    let exr = |m: &penumbra_calib::objects::Map| {
        penumbra_gpu::image::encode_exr_rgba32f(m.width as u32, m.height as u32, &m.rgba).unwrap()
    };
    for (p, name) in ["a", "b"].iter().enumerate() {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr(&room.to_camera(p).0)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(&room.from_camera(p))).unwrap();
    }
    f.call("scan.scene", json!({"scans": ["a", "b"], "min_object": 500}));
    // Wall, top, front, floor: every face its own region, the floor off.
    let r = f.call("scan.regions", json!({}));
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    assert_eq!(r["regions"].as_array().unwrap().len(), 3, "{r}");
    assert_eq!(r["disabled"].as_array().unwrap().len(), 1, "{r}");
    assert_eq!(r["disabled"][0]["kind"], "floor", "{r}");
    assert_eq!(r["disabled"][0]["by"], "floor", "{r}");
    let at = |face: u64| -> Json {
        r["faces"].as_array().unwrap().iter().find(|x| x["face"] == face).unwrap()["at"].clone()
    };
    let (wall, top, front, floor) = (at(1), at(2), at(3), at(4));
    for file in
        ["regions_camera.png", "regions_0.png", "regions_1.png", "regions_view.png", "regions_reply.json"]
    {
        assert!(dir.join("scene").join(file).exists(), "{file}");
    }
    assert!(!dir.join("scene/regions.json").exists(), "nothing to save yet");
    // The front and the top one region; saved; the floor still off.
    let r = f.call("scan.regions", json!({"edit": [{"op": "merge", "at": [front, top], "name": "crate"}]}));
    let regions = r["regions"].as_array().unwrap();
    assert_eq!(regions.len(), 2, "{r}");
    let crate_region = regions.iter().find(|x| x["name"] == "crate").unwrap();
    assert_eq!(crate_region["faces"], json!([2, 3]), "{r}");
    let saved: Json =
        serde_json::from_str(&std::fs::read_to_string(dir.join("scene/regions.json")).unwrap()).unwrap();
    assert_eq!(saved["regions"].as_array().unwrap().len(), 1, "{saved}");
    // The wall off, then back to the default; the floor on.
    let r = f.call("scan.regions", json!({"edit": [{"op": "disable", "at": wall}]}));
    assert_eq!(r["regions"].as_array().unwrap().len(), 1, "{r}");
    let r =
        f.call("scan.regions", json!({"edit": [{"op": "auto", "at": wall}, {"op": "enable", "at": floor}]}));
    assert_eq!(r["regions"].as_array().unwrap().len(), 3, "{r}");
    assert!(r["disabled"].as_array().unwrap().is_empty(), "{r}");
    // The top out of the crate again: four regions, the crate's name and the floor's flag kept.
    let r = f.call("scan.regions", json!({"edit": [{"op": "split", "at": top}]}));
    assert_eq!(r["regions"].as_array().unwrap().len(), 4, "{r}");
    let saved: Json =
        serde_json::from_str(&std::fs::read_to_string(dir.join("scene/regions.json")).unwrap()).unwrap();
    assert_eq!(saved["regions"].as_array().unwrap().len(), 2, "{saved}");
    assert_eq!(saved["regions"][0]["name"], "crate", "{saved}");
    assert_eq!(saved["regions"][1]["enabled"], true, "{saved}");
    // The camera's labels: four regions, 8-bit, nothing on the ball.
    let labels =
        penumbra_gpu::image::decode_file_raw(&dir.join("scene/regions_camera.png"), 8192, 1 << 24).unwrap();
    let objects =
        penumbra_gpu::image::decode_file_raw(&dir.join("scene/objects_camera.png"), 8192, 1 << 24).unwrap();
    let value = |p: &[f32; 4], s: f32| (p[0] * s).round() as u32;
    let highest = labels.rgba.iter().map(|p| value(p, labels.scale)).max().unwrap();
    assert_eq!(highest, 4);
    let on_ball = labels
        .rgba
        .iter()
        .zip(&objects.rgba)
        .filter(|(l, o)| value(l, labels.scale) > 0 && value(o, objects.scale) > 0)
        .count();
    assert_eq!(on_ball, 0);
    // Seeds on nothing are reported, bad edits refused.
    let r = f.call("scan.regions", json!({"edit": [{"op": "disable", "at": [-5, -5]}]}));
    assert!(r["warnings"][0].as_str().unwrap().contains("no face"), "{r}");
    assert!(f.fail("scan.regions", json!({"edit": [{"op": "glue", "at": [1, 1]}]})).contains("glue"));
    assert!(f.fail("scan.regions", json!({"seam": 99})).contains("seam"));
    assert!(f.fail("scan.regions", json!({"scene": "nowhere"})).contains("scan.scene"));
}

/// A node whose job always finishes inside the cook that starts it, after that cook has looked for
/// a result: the cook shows the value before.
struct FinishesLate {
    pool: penumbra_graph::JobPool,
    slot: penumbra_graph::AsyncSlot<f64>,
}

impl penumbra_graph::Operator for FinishesLate {
    fn cook(
        &mut self,
        cx: &penumbra_graph::CookContext<'_>,
    ) -> std::result::Result<penumbra_graph::Cooked, penumbra_graph::CookError> {
        self.slot.poll();
        if cx.first_cook() || cx.params_changed() {
            let value = cx.float("value")?;
            let (tx, rx) = std::sync::mpsc::channel();
            let waker = cx.waker();
            let notify = move || {
                tx.send(()).ok();
                waker.wake();
            };
            self.slot.start(self.pool.spawn(move |_| Ok(value), Some(Box::new(notify))));
            rx.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        let v = *self.slot.latest().ok_or(penumbra_graph::CookError::Pending)?;
        let chans = penumbra_core::Chans::single(penumbra_core::Name::new("v").unwrap(), v, 60.0).unwrap();
        Ok(penumbra_graph::Cooked::Outputs(vec![penumbra_graph::Data::new(
            penumbra_graph::DataKind::Chan,
            chans,
        )]))
    }

    fn job_status(&self) -> Option<penumbra_graph::JobStatus> {
        Some(self.slot.status())
    }
}

#[test]
fn a_snapshot_waits_for_a_job_that_finished_after_the_cook_looked() {
    use penumbra_graph::{AsyncSlot, DataKind, FnNodeType, JobPool, NodeDesc, Operator};
    let dir = ScratchDir::unborn("engine-snapshot-late");
    let mut types = penumbra_ops::builtin_types().unwrap();
    let desc = NodeDesc::new("test.late", "Shows a value one cook late")
        .param(penumbra_core::ParamSpec::float("value", 1.0))
        .output("out", DataKind::Chan);
    types
        .register(FnNodeType::new(desc, || {
            Box::new(FinishesLate { pool: JobPool::new(1).unwrap(), slot: AsyncSlot::new() })
                as Box<dyn Operator>
        }))
        .unwrap();
    let session = Arc::new(Session::open(dir.path(), Arc::new(types), &Content::default()).unwrap());
    let engine = Engine::start(session).unwrap();
    let registry = crate::engine_registry(&engine);
    let f = Fixture { engine, registry, _dir: dir };
    f.call("node.create", json!({"path": "/late", "kind": "test.late"}));
    let id = f.engine.session().doc().snapshot().resolve(&"/late".parse().unwrap()).unwrap();
    let value = || {
        let (data, status) = crate::commands::cook_now(&f.engine, id, 0).unwrap();
        let v = data.and_then(|d| d.get::<penumbra_core::Chans>().and_then(|c| c.value(None)));
        v.unwrap_or_else(|| panic!("no value: {status:?}"))
    };
    assert_eq!(value(), 1.0);
    f.call("node.set", json!({"path": "/late", "params": {"value": 2.0}}));
    assert_eq!(value(), 2.0, "the result of the job before");
}

#[test]
fn a_face_gets_a_template_and_content_delivered_for_it_lands_on_it() {
    use penumbra_calib::synthetic::Room;
    let f = Fixture::new("scan_face_template");
    let dir = f.engine.session().dir().to_path_buf();
    let room = Room::default();
    let exr = |m: &penumbra_calib::objects::Map| {
        penumbra_gpu::image::encode_exr_rgba32f(m.width as u32, m.height as u32, &m.rgba).unwrap()
    };
    for (p, name) in ["a", "b"].iter().enumerate() {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr(&room.to_camera(p).0)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(&room.from_camera(p))).unwrap();
    }
    assert!(f.fail("scan.faces", json!({})).contains("scan.scene"));
    f.call("scan.scene", json!({"scans": ["a", "b"], "min_object": 500, "rectify": []}));
    // A scene.json from before the plane data reads as well: take it out again.
    let file = dir.join("scene/scene.json");
    let mut scene: Json = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    scene.as_object_mut().unwrap().remove("coordinates");
    for p in scene["planes"].as_array_mut().unwrap() {
        let p = p.as_object_mut().unwrap();
        assert!(p.remove("projector_to_camera").is_some() && p.remove("camera_to_projector").is_some());
    }
    std::fs::write(&file, serde_json::to_vec_pretty(&scene).unwrap()).unwrap();
    // Wall, top, front, floor.
    let r = f.call("scan.faces", json!({}));
    let names: Vec<&str> =
        r["faces"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["face 1", "face 2", "face 3", "face 4"], "{r}");
    assert_eq!(r["faces"][1]["template"], false, "{r}");

    // The top (6 x 4, seen from above at an angle) and the front (6 x 3.1): rectified. The
    // camera looks square at the crate, so the corners do not tell its focal length: given.
    let r = f.call("scan.face_template", json!({"faces": [2, "face 3"], "size": 300}));
    assert_eq!(r["faces"][0]["aspect_from"], "estimated, focal length assumed", "{r}");
    let r = f.call("scan.face_template", json!({"faces": [2, "face 3"], "size": 300, "focal": room.focal}));
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    let top = &r["faces"][0];
    assert_eq!(top["frame"], "rectified", "{r}");
    assert_eq!(top["aspect_from"], "estimated with the focal length given", "{r}");
    let aspect = |j: &Json| j["aspect"][0].as_f64().unwrap() / j["aspect"][1].as_f64().unwrap();
    assert!((aspect(top) - 1.5).abs() < 0.08, "{r}");
    assert!((aspect(&r["faces"][1]) - 6.0 / 3.1).abs() < 0.12, "{r}");
    assert_eq!(top["size"][0], 300, "{r}");
    for file in ["template.png", "mask.png", "uv.png", "uv_camera.exr", "uv_0.exr", "uv_1.exr", "face.json"] {
        assert!(dir.join("scene/faces/face_2").join(file).exists(), "{file}");
    }
    assert!(dir.join("scene/faces/faces.json").exists());
    let listed = f.call("scan.faces", json!({}));
    assert_eq!(listed["faces"][1]["template"], true);
    // Normals in the camera's frame: the top's up in the room, the front's towards the camera.
    // The camera looks along +z of the room, tilted down; its frame is x right, y down, z forward.
    let fw = {
        let f = [room.target[0] - room.eye[0], room.target[1] - room.eye[1], room.target[2] - room.eye[2]];
        let l = (f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt();
        f.map(|v| v / l)
    };
    // The right is the room's x; down = right x forward.
    let down = [0.0, -fw[2], fw[1]];
    let in_camera = |n: [f64; 3]| {
        let dot = |a: [f64; 3]| a[0] * n[0] + a[1] * n[1] + a[2] * n[2];
        [dot([1.0, 0.0, 0.0]), dot(down), dot(fw)]
    };
    for (face, room_normal) in [(top, [0.0, 1.0, 0.0]), (&r["faces"][1], [0.0, 0.0, -1.0])] {
        let n: Vec<f64> = serde_json::from_value(face["normal"]["camera"].clone()).unwrap();
        let want = in_camera(room_normal);
        let off = (n[0] * want[0] + n[1] * want[1] + n[2] * want[2]).clamp(-1.0, 1.0).acos().to_degrees();
        assert!(off < 3.0, "{}: {off} degrees, {n:?} vs {want:?}", face["name"]);
        assert_eq!(face["normal"]["focal_from"], "given");
    }
    assert_eq!(listed["faces"][1]["normal"], top["normal"], "{listed}");
    // Each projector's plane fit takes the face's middle to the same camera pixel.
    let rows = |j: &Json| {
        let r: Vec<Vec<f64>> = serde_json::from_value(j.clone()).unwrap();
        penumbra_calib::Homography::from_rows([
            [r[0][0], r[0][1], r[0][2]],
            [r[1][0], r[1][1], r[1][2]],
            [r[2][0], r[2][1], r[2][2]],
        ])
    };
    let middle = rows(&top["uv_to_camera"]).apply([0.5, 0.5]).unwrap();
    for p in top["projectors"].as_array().unwrap() {
        let in_projector = rows(&p["projector_to_uv"]).inverse().unwrap().apply([0.5, 0.5]).unwrap();
        let c = rows(&p["projector_to_camera"]).apply(in_projector).unwrap();
        assert!((c[0] - middle[0]).hypot(c[1] - middle[1]) < 1e-6, "{c:?} vs {middle:?}");
    }
    // The mask: the ball stands on the top, so part of it is grey; most of it white.
    let mask = penumbra_gpu::image::decode_file_raw(&dir.join("scene/faces/face_2/mask.png"), 8192, 1 << 24)
        .unwrap();
    let white = mask.rgba.iter().filter(|p| p[0] > 0.9).count() as f64 / mask.rgba.len() as f64;
    let grey = mask.rgba.iter().filter(|p| (p[0] - 0.5).abs() < 0.1).count();
    assert!(white > 0.7 && grey > 0, "{white} {grey}");

    // Content delivered for the top: left half red, right half blue.
    let (w, h) = (64u32, 40u32);
    let picture: Vec<u8> =
        (0..w * h).flat_map(|i| if i % w < w / 2 { [255, 0, 0, 255] } else { [0, 0, 255, 255] }).collect();
    std::fs::write(dir.join("delivered.png"), penumbra_gpu::encode_png_rgba8(w, h, picture).unwrap())
        .unwrap();
    let Some(gpu) = warp() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call(
        "node.create",
        json!({"path": "/clip", "kind": "tex.image_file", "params": {"file": "delivered.png"}}),
    );
    f.call("node.create", json!({"path": "/on", "kind": "tex.face_content", "params": {"face": "face 7"}}));
    f.call("node.connect", json!({"from": "/clip", "to": "/on", "input": "in"}));
    assert!(f.fail("node.snapshot", json!({"path": "/on"})).contains("no template"));
    f.call("node.set", json!({"path": "/on", "params": {"face": "2"}}));
    let shot = dir.join("on.png");
    let r = f.call("node.snapshot", json!({"path": "/on", "file": shot}));
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(480), Some(360)), "{r}");
    let png = penumbra_gpu::image::decode_file_raw(&shot, 8192, 1 << 24).unwrap();
    let at = |p: [f64; 3]| {
        let c = room.camera_point(p).unwrap();
        png.rgba[c[1] as usize * 480 + c[0] as usize]
    };
    // u runs along the top's far edge from its far left corner: the left of the crate.
    let left = at(room.top_point(0, 0.2, 0.1));
    let right = at(room.top_point(0, 0.8, 0.1));
    assert!(left[0] > 0.9 && left[2] < 0.1 && left[3] > 0.9, "{left:?}");
    assert!(right[2] > 0.9 && right[0] < 0.1, "{right:?}");
    // Nothing on the wall or the front.
    assert!(at(room.front_point(0, 0.5, 0.5))[3] < 0.01);
    // Projector 0: its own pixels, half red half blue too.
    f.call("node.set", json!({"path": "/on", "params": {"projector": 0}}));
    let r = f.call("node.snapshot", json!({"path": "/on"}));
    assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(400), Some(300)), "{r}");
    let mean = |k: usize| r["stats"]["mean"][k].as_f64().unwrap();
    assert!(mean(0) > 0.004 && mean(2) > 0.004 && mean(1) < 0.001, "{r}");

    assert!(f.fail("scan.face_template", json!({"faces": [9]})).contains("no face"));
    assert!(f.fail("scan.face_template", json!({"size": 4})).contains("size"));
    assert!(
        f.fail("scan.face_template", json!({"faces": [{"face": 2, "aspect": [0, 1]}]})).contains("aspect")
    );
}

#[test]
fn scene_rectifies_any_face_of_a_crate_landscape() {
    use penumbra_calib::synthetic::Room;
    let f = Fixture::new("scan_scene_landscape");
    let dir = f.engine.session().dir().to_path_buf();
    let room = Room::landscape();
    let exr = |m: &penumbra_calib::objects::Map| {
        penumbra_gpu::image::encode_exr_rgba32f(m.width as u32, m.height as u32, &m.rgba).unwrap()
    };
    for (p, name) in ["a", "b"].iter().enumerate() {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr(&room.to_camera(p).0)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(&room.from_camera(p))).unwrap();
    }
    let r = f.call("scan.scene", json!({"scans": ["a", "b"], "min_object": 1500}));
    // Floor, wall, three tops and three fronts at least (the sliver of a side in the gap, pieces
    // of floor and wall cut off by the crates may come on top).
    assert!(r["planes"].as_array().unwrap().len() >= 8, "{r}");
    assert_eq!(r["objects"].as_array().unwrap().len(), 1, "{r}");
    // The stacked crate's front: its number from the camera picture of the faces.
    let (cw, _) = room.camera;
    let faces =
        penumbra_gpu::image::decode_file_raw(&dir.join("scene/planes_camera.png"), 8192, 1 << 24).unwrap();
    let at = |p: [f64; 3]| {
        let c = room.camera_point(p).unwrap();
        (faces.rgba[c[1] as usize * cw + c[0] as usize][0] * faces.scale).round() as u16
    };
    let front = at(room.front_point(2, 0.5, 0.5));
    assert!(front > 0 && front != at(room.front_point(0, 0.5, 0.5)), "{r}");
    // The support is the right crate's top, and differs from the left one's.
    assert_eq!(r["support"]["plane"].as_u64().unwrap() as u16, at(room.top_point(1, 0.2, 0.8)), "{r}");
    assert_ne!(at(room.top_point(0, 0.5, 0.5)), at(room.top_point(1, 0.2, 0.8)), "{r}");

    let r = f.call(
        "scan.scene",
        json!({"scans": ["a", "b"], "min_object": 1500, "out": "front", "rectify": [{"plane": front, "aspect": [60, 31]}]}),
    );
    if let Ok(to) = std::env::var("PENUMBRA_DUMP") {
        for file in ["scene_view.png", "scene_0.png", "scene_1.png"] {
            std::fs::copy(dir.join("front").join(file), PathBuf::from(&to).join(format!("landscape_{file}")))
                .unwrap();
        }
    }
    let face = &r["rectified"][0];
    assert_eq!(face["corners_from"], "found", "{r}");
    let corners = face["corners"].as_array().unwrap();
    for (k, (u, v)) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().enumerate() {
        let want = room.camera_point(room.front_point(2, *u, *v)).unwrap();
        let got = [corners[k][0].as_f64().unwrap(), corners[k][1].as_f64().unwrap()];
        assert!((got[0] - want[0]).hypot(got[1] - want[1]) < 2.0, "corner {k}: {got:?} vs {want:?}");
    }
    let uv = penumbra_gpu::image::decode_file_raw(
        &dir.join(format!("front/uv_{front}_camera.exr")),
        8192,
        1 << 24,
    )
    .unwrap();
    let c = room.camera_point(room.front_point(2, 0.3, 0.6)).unwrap();
    let px = uv.rgba[c[1] as usize * cw + c[0] as usize];
    assert!((px[0] - 0.3).abs() < 0.02 && (px[1] - 0.6).abs() < 0.02 && px[2] == 1.0, "{px:?}");
    // Corners given are taken as they are.
    let given = json!([[100, 100], [200, 100], [200, 150], [100, 150]]);
    let r = f.call(
        "scan.scene",
        json!({"scans": ["a"], "out": "given", "rectify": [{"plane": 1, "aspect": [1, 1], "corners": given}]}),
    );
    assert_eq!(r["rectified"][0]["corners_from"], "given", "{r}");
}

#[test]
fn a_rectified_face_is_covered_where_it_does_not_decode() {
    use penumbra_calib::synthetic::{BOX, Room, Surface};
    let f = Fixture::new("scan_scene_cover");
    let dir = f.engine.session().dir().to_path_buf();
    let room = Room::default();
    // A glossy patch on the crate's top, front left of the ball, that decodes in no projector.
    let glossy = |s: Surface, pt: [f64; 3]| {
        let (u, v) = ((pt[0] - BOX[0][0]) / 6.0, (BOX[2][1] - pt[2]) / 4.0);
        s == Surface::Top && (0.03..0.25).contains(&u) && (0.55..0.95).contains(&v)
    };
    let none = [-1.0, -1.0, 0.0, 1.0];
    let exr = |m: &penumbra_calib::objects::Map| {
        penumbra_gpu::image::encode_exr_rgba32f(m.width as u32, m.height as u32, &m.rgba).unwrap()
    };
    let seen = room.camera_truth();
    let mut dark = Vec::new();
    for (p, name) in ["a", "b"].iter().enumerate() {
        let (mut to, truth) = room.to_camera(p);
        for (px, t) in to.rgba.iter_mut().zip(&truth) {
            if t.is_some_and(|(s, pt)| glossy(s, pt)) {
                *px = none;
            }
        }
        let mut from = room.from_camera(p);
        for (px, t) in from.rgba.iter_mut().zip(&seen) {
            if t.is_some_and(|(s, pt)| glossy(s, pt)) {
                *px = none;
            }
        }
        if p == 0 {
            dark = truth.iter().map(|t| t.is_some_and(|(s, pt)| glossy(s, pt))).collect();
        }
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr(&to)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(&from)).unwrap();
    }
    let r = f.call("scan.scene", json!({"scans": ["a", "b"], "min_object": 500}));
    let top = r["support"]["plane"].as_u64().unwrap();
    let corners: Vec<Json> = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
        .iter()
        .map(|(u, v)| json!(room.camera_point(room.top_point(0, *u, *v)).unwrap()))
        .collect();
    let r = f.call(
        "scan.scene",
        json!({"scans": ["a", "b"], "min_object": 500, "out": "cover",
               "rectify": [{"plane": top, "aspect": [60, 40], "corners": corners}]}),
    );
    assert_eq!(r["rectified"][0]["corners_from"], "given", "{r}");
    let read = |name: String| {
        penumbra_gpu::image::decode_file_raw(&dir.join("cover").join(name), 8192, 1 << 24).unwrap()
    };
    // In the camera's picture: the glossy patch is the face, with its u and v; the ball is an object.
    let uv = read(format!("uv_{top}_camera.exr"));
    let (cw, _) = room.camera;
    let (mut patch, mut ball, mut ball_inside) = (0, 0, 0);
    for (c, t) in seen.iter().enumerate() {
        let px = uv.rgba[c];
        match t {
            Some((s, pt)) if glossy(*s, *pt) => {
                let want = [(pt[0] - BOX[0][0]) / 6.0, (BOX[2][1] - pt[2]) / 4.0];
                assert!(
                    px[2] == 1.0
                        && (f64::from(px[0]) - want[0]).abs() < 0.02
                        && (f64::from(px[1]) - want[1]).abs() < 0.02,
                    "camera {} {}: {px:?} vs {want:?}",
                    c % cw,
                    c / cw
                );
                patch += 1;
            }
            // The ball's foot may go to the face it stands on; above it, it is an object.
            Some((Surface::Ball, pt)) if px[2] > 0.0 && pt[1] > BOX[1][1] + 0.5 => {
                ball_inside += 1;
                ball += usize::from(px[2] == 0.5);
            }
            _ => {}
        }
    }
    assert!(patch > 300, "{patch} camera pixels on the glossy patch");
    assert!(
        ball_inside > 300 && ball * 10 > ball_inside * 9,
        "{ball} of {ball_inside} ball pixels an object"
    );
    // In projector 0's: the same.
    let uv = read(format!("uv_{top}_0.exr"));
    let lit: Vec<&[f32; 4]> = dark.iter().zip(&uv.rgba).filter(|(d, _)| **d).map(|(_, px)| px).collect();
    assert!(lit.len() > 300 && lit.iter().all(|px| px[2] == 1.0), "{} glossy projector pixels", lit.len());
}

#[test]
fn synthetic_scans_go_through_scan_scene_like_real_ones() {
    let f = Fixture::new("scan_synthetic");
    let dir = f.engine.session().dir().to_path_buf();
    let r = f.call("scan.synthetic", json!({"scale": 1}));
    assert_eq!(r["camera"], json!([480, 270]), "{r}");
    for name in ["a", "b"] {
        for file in ["proj_to_cam.exr", "cam_to_proj.exr", "scene.png", "quality.png", "photo.png"] {
            assert!(dir.join("synthetic").join(name).join(file).exists(), "{name}/{file}");
        }
    }
    let r = f.call("scan.scene", json!({"scans": ["synthetic/a", "synthetic/b"]}));
    assert_eq!(r["objects"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["planes"].as_array().unwrap().len() >= 10, "{r}");
    // The support is the crate the pumpkin stands on, rectified, with heights from both.
    assert_eq!(r["rectified"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["projectors"][1]["heights"]["to_first"]["correlation"].as_f64().unwrap() > 0.9, "{r}");

    assert!(f.fail("scan.synthetic", json!({"room": "attic"})).contains("attic"));
    assert!(f.fail("scan.synthetic", json!({"scale": 100})).contains("scale"));
    assert!(f.fail("scan.synthetic", json!({"room": "crate", "scale": 2})).contains("scale"));
    assert!(f.fail("scan.synthetic", json!({"noise": -1})).contains("noise"));
    assert!(f.fail("scan.synthetic", json!({"outliers": 0.5})).contains("outliers"));
}

#[test]
fn relief_heights_and_masks_from_two_scans() {
    let f = Fixture::new("scan_relief");
    let dir = f.engine.session().dir().to_path_buf();
    // Two 160 x 120 projectors seen by a 200 x 150 camera alike, a panel with a bump standing in
    // front of the wall; the second sees twice the first one's parallax.
    let (pw, ph, cw, ch) = (160usize, 120usize, 200usize, 150usize);
    let on_panel = |x: usize, y: usize| (14..146).contains(&x) && (12..108).contains(&y);
    let bump = |x: usize, y: usize| {
        let (dx, dy) = (x as f32 - 80.0, y as f32 - 60.0);
        4.0 * (-(dx * dx + dy * dy) / 450.0).exp()
    };
    let write_scan = |name: &str, gain: f32| {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        let mut p2c = Vec::new();
        for y in 0..ph {
            for x in 0..pw {
                let d = if on_panel(x, y) { bump(x, y) } else { -12.0 } * gain;
                let (cx, cy) = (x as f32 * 1.1 + 15.0 + d, y as f32 * 1.1 + 5.0);
                p2c.push([cx / cw as f32, cy / ch as f32, 1.0, 1.0]);
            }
        }
        let mut c2p = Vec::new();
        for y in 0..ch {
            for x in 0..cw {
                let (u, v) = ((x as f32 + 0.5 - 15.0) / 1.1, (y as f32 + 0.5 - 5.0) / 1.1);
                let inside = (0.0..pw as f32).contains(&u) && (0.0..ph as f32).contains(&v);
                c2p.push(if inside {
                    [u / pw as f32, v / ph as f32, 1.0, 1.0]
                } else {
                    [-1.0, -1.0, 0.0, 1.0]
                });
            }
        }
        let exr = |w: usize, h: usize, d: &[[f32; 4]]| {
            penumbra_gpu::image::encode_exr_rgba32f(w as u32, h as u32, d).unwrap()
        };
        std::fs::write(folder.join("proj_to_cam.exr"), exr(pw, ph, &p2c)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(cw, ch, &c2p)).unwrap();
    };
    write_scan("a", 1.0);
    write_scan("b", 2.0);
    let r = f.call("scan.relief", json!({"scans": ["a", "b"]}));
    assert!(r["warnings"].as_array().unwrap().is_empty(), "{r}");
    let p = &r["projectors"];
    assert_eq!(p[0]["sign"]["heuristic"]["by"], "wall behind", "{r}");
    let k = p[1]["to_first"]["scale"].as_f64().unwrap();
    assert!((k - 0.5).abs() < 0.03, "{r}");
    assert!(p[1]["to_first"]["overlap"].as_u64().unwrap() > 8000, "{r}");
    // Peak up, the mask on the panel only.
    let h = penumbra_gpu::image::decode_file_raw(&dir.join("relief/height_0.exr"), 8192, 1 << 24).unwrap();
    let at = |x: usize, y: usize| h.rgba[y * pw + x][0];
    assert!(at(80, 60) > 0.9 && at(25, 100) < 0.3, "{} {}", at(80, 60), at(25, 100));
    let m = penumbra_gpu::image::decode_file_raw(&dir.join("relief/mask_1.png"), 8192, 1 << 24).unwrap();
    assert_eq!(m.rgba[60 * pw + 80][0] * m.scale, 255.0);
    assert_eq!(m.rgba[2 * pw + 2][0], 0.0);
    assert!(dir.join("relief/height_camera.exr").exists() && dir.join("relief/relief_view.png").exists());
    // The sign pinned the other way turns both over.
    let r = f.call(
        "scan.relief",
        json!({"scans": ["a", "b"], "sign": -p[0]["sign"]["as_param"].as_f64().unwrap(), "out": "flipped"}),
    );
    let h = penumbra_gpu::image::decode_file_raw(&dir.join("flipped/height_1.exr"), 8192, 1 << 24).unwrap();
    assert!(h.rgba[60 * pw + 80][0] < 0.1, "{r}");

    assert!(f.fail("scan.relief", json!({"scans": []})).contains("scans"));
    assert!(f.fail("scan.relief", json!({"scans": ["nowhere"]})).contains("nowhere"));
    assert!(f.fail("scan.relief", json!({"scans": ["a"], "sign": 2})).contains("sign"));
    assert!(f.fail("scan.relief", json!({"scans": ["a"], "scale": "median"})).contains("symmetric"));
    assert!(f.fail("scan.relief", json!({"scans": ["a"], "jump": -1})).contains("jump"));
}

#[test]
fn a_face_given_by_its_corners_alone_is_claimed_and_carries_the_objects() {
    use penumbra_calib::synthetic::Room;
    let f = Fixture::new("scan_scene_claim");
    let dir = f.engine.session().dir().to_path_buf();
    let room = Room::default();
    let exr = |m: &penumbra_calib::objects::Map| {
        penumbra_gpu::image::encode_exr_rgba32f(m.width as u32, m.height as u32, &m.rgba).unwrap()
    };
    for (p, name) in ["a", "b"].iter().enumerate() {
        let folder = dir.join(name);
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("proj_to_cam.exr"), exr(&room.to_camera(p).0)).unwrap();
        std::fs::write(folder.join("cam_to_proj.exr"), exr(&room.from_camera(p))).unwrap();
    }
    let corners: Vec<Json> = [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]
        .iter()
        .map(|(u, v)| json!(room.camera_point(room.top_point(0, *u, *v)).unwrap()))
        .collect();
    let r = f.call(
        "scan.scene",
        json!({"scans": ["a", "b"], "min_object": 500, "support": "rectified",
               "rectify": [{"aspect": [60, 40], "corners": corners}]}),
    );
    let plane = r["rectified"][0]["plane"].as_u64().unwrap();
    assert_eq!(r["support"]["plane"].as_u64(), Some(plane), "{r}");
    assert_eq!(r["support"]["by"], "the rectified face", "{r}");
    assert_eq!(r["objects"].as_array().unwrap().len(), 1, "{r}");
    let faces =
        penumbra_gpu::image::decode_file_raw(&dir.join("scene/planes_camera.png"), 8192, 1 << 24).unwrap();
    let (cw, _) = room.camera;
    let c = room.camera_point(room.top_point(0, 0.2, 0.8)).unwrap();
    let at = (faces.rgba[c[1] as usize * cw + c[0] as usize][0] * faces.scale).round() as u64;
    assert_eq!(at, plane, "{r}");
    // Both projectors light the top: one face in both, with its fit reported.
    let fits = r["rectified"][0]["projector_fit"].as_array().unwrap();
    assert!(fits.iter().all(|f| f["pixels"].as_u64().unwrap() > 1000), "{r}");

    let bad = f.fail("scan.scene", json!({"scans": ["a"], "rectify": [{"aspect": [1, 1]}]}));
    assert!(bad.contains("`plane`, its `corners`"), "{bad}");
    let bad = f.fail("scan.scene", json!({"scans": ["a"], "support": "top"}));
    assert!(bad.contains("rectified"), "{bad}");
}

#[test]
fn palettes_are_listed_set_and_removed() {
    let f = Fixture::new("palettes");
    let file = f.engine.session().dir().join(penumbra_core::palette::FILE);
    let list = f.call("palette.list", json!({}));
    let names: Vec<&str> =
        list["palettes"].as_array().unwrap().iter().filter_map(|p| p["name"].as_str()).collect();
    assert_eq!(&names[..3], ["sea", "blood", "candy"]);
    assert_eq!(list["palettes"][1]["colours"], json!(["#31aaa9", "#f8e0a4", "#a82020", "#6c1a1a"]));

    let r = f.call("palette.set", json!({"name": "dusk", "colours": "https://coolors.co/2c3e50-fd746c"}));
    assert_eq!(r["created"], true);
    let r = f.call("palette.set", json!({"name": "dawn", "colours": ["#ff0000", "00ff0080"]}));
    assert_eq!(r["palette"]["colours"], json!(["#ff0000", "#00ff0080"]));
    let r = f.call("palette.set", json!({"name": "Dusk", "colours": "000000"}));
    assert_eq!(r["created"], false);
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(text.starts_with('#') && text.contains("Dusk: #000000\ndawn: #ff0000 #00ff0080\n"), "{text}");
    let list = f.call("palette.list", json!({}));
    let last = list["palettes"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["name"], "dawn");
    assert_eq!(last["source"], "project");

    assert!(f.fail("palette.set", json!({"name": "blood", "colours": "000000"})).contains("built-in"));
    assert!(f.fail("palette.set", json!({"name": "9x", "colours": "000000"})).contains("no palette name"));
    assert!(f.fail("palette.set", json!({"name": "x", "colours": "nope"})).contains("no hex colour"));
    assert!(f.fail("palette.remove", json!({"name": "blood"})).contains("built in"));
    f.call("palette.remove", json!({"name": "dusk"}));
    assert!(f.fail("palette.remove", json!({"name": "dusk"})).contains("its own: dawn"));
    // Hand-written lines that do not parse are reported, not lost.
    std::fs::write(&file, "dawn: ff0000\nnot a palette\n").unwrap();
    let list = f.call("palette.list", json!({}));
    assert!(list["notes"][0].as_str().unwrap().contains("line 2"), "{list}");
    f.call("palette.set", json!({"name": "noon", "colours": "ffffff"}));
    assert!(std::fs::read_to_string(&file).unwrap().contains("not a palette\nnoon: #ffffff\n"));
}

#[test]
fn show_mode_locks_the_project_and_is_kept_in_its_file() {
    let f = Fixture::new("show");
    let kept = f._dir.join("data").join(crate::show::FILE);
    assert!(!f.engine.set_show_file(Some(kept.clone())));
    f.call("node.create", json!({"path": "/c", "kind": "chan.constant"}));
    eventually("autosave", || f.file().contains("\"/c\""));
    let status = f.call("show.lock", json!({}));
    assert_eq!(status["on"], true, "{status}");
    assert_eq!(f.call("project.info", json!({}))["locked"], true);

    // Edits and moves are refused with a message that says how to end it.
    let e = f.fail("node.set", json!({"path": "/c", "params": {"value0": 0.5}}));
    assert!(e.contains("show mode is on") && e.contains("show.unlock"), "{e}");
    f.fail("node.place", json!({"nodes": {"/c": [100.0, 100.0]}}));
    f.fail("node.create", json!({"path": "/d", "kind": "chan.constant"}));
    f.fail("history.undo", json!({}));
    for m in ["project.save", "edit.begin", "palette.set", "project.demo"] {
        let e = f.fail(m, json!({}));
        assert!(e.contains("show mode is on"), "{m}: {e}");
    }
    // The test aid that ends the GPU device would end the show.
    let e = f.fail("gpu.simulate_loss", json!({"confirm": true}));
    assert!(e.contains("would end the show"), "{e}");
    // Reading and the clock still work.
    f.call("node.info", json!({"path": "/c"}));
    f.call("cook.play", json!({"playing": true}));

    // The file is not reloaded while locked.
    let before = f.file();
    let edited = before.replace("\"/c\"", "\"/e\": (kind: \"chan.constant\"),\n        \"/c\"");
    std::fs::write(f.engine.session().file(), &edited).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    f.fail("node.info", json!({"path": "/e"}));
    assert_eq!(f.file(), edited, "and not written over");

    // Kept across a restart: a new engine reading the file starts locked.
    assert!(crate::show::read(&kept).on);
    let g = Fixture::new("show-again");
    assert!(g.engine.set_show_file(Some(kept.clone())));
    assert!(g.engine.session().locked());
    drop(g);

    let status = f.call("show.unlock", json!({}));
    assert_eq!(status["on"], false, "{status}");
    assert!(!crate::show::read(&kept).on);
    eventually("the file edit merges after unlocking", || {
        f.registry.dispatch("node.info", &json!({"path": "/e"}))["ok"] == true
    });
    f.call("node.set", json!({"path": "/c", "params": {"value0": 0.5}}));
}

#[test]
fn scan_folders_and_a_blend_in_the_background() {
    let f = Fixture::new("scan_folders_blend");
    assert_eq!(f.call("scan.folders", json!({}))["scans"], json!([]));
    f.call("scan.synthetic", json!({"room": "crate"}));
    f.call("node.create", json!({"path": "/a", "kind": "out.projector"}));
    let r = f.call("scan.folders", json!({}));
    let scans = r["scans"].as_array().unwrap();
    let folders: Vec<&str> = scans.iter().map(|s| s["folder"].as_str().unwrap()).collect();
    assert_eq!(folders, ["synthetic/a", "synthetic/b"], "{r}");
    // Named after a projector: it belongs to it.
    assert_eq!(scans[0]["projector"], "/a", "{r}");
    assert!(scans[1]["projector"].is_null() && scans[0]["blended"] == false, "{r}");

    let r = f.call("scan.blend", json!({"scans": folders, "into_scans": true, "wait": false}));
    assert_eq!(r["started"], true, "{r}");
    let started = std::time::Instant::now();
    let last = loop {
        let s = f.call("job.status", json!({}));
        if s["running"].is_null() {
            break s["last"]["scan.blend"].clone();
        }
        assert!(started.elapsed().as_secs() < 60, "{s}");
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert_eq!(last["ok"], true, "{last}");
    assert!(last["reply"]["overlap"]["camera_pixels"].as_u64().unwrap() > 0, "{last}");
    let r = f.call("scan.folders", json!({}));
    assert!(r["scans"].as_array().unwrap().iter().all(|s| s["blended"] == true), "{r}");

    // A failed job keeps its error.
    f.call("scan.blend", json!({"scans": ["nowhere"], "wait": false}));
    let last = loop {
        let s = f.call("job.status", json!({}));
        if s["running"].is_null() {
            break s["last"]["scan.blend"].clone();
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    };
    assert!(last["ok"] == false && last["message"].as_str().unwrap().contains("nowhere"), "{last}");
}

#[test]
fn a_stepping_clock_moves_only_by_steps() {
    let f = Fixture::new("stepping");
    assert!(f.fail("cook.step", json!({})).contains("not stepping"));
    let start = f.call("cook.stepping", json!({}))["frame"].as_i64().unwrap();
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(f.call("cook.status", json!({}))["frame"].as_i64(), Some(start), "the timer moved it");
    let pass_before = f.engine.view().pass;
    let r = f.call("cook.step", json!({"frames": 3}));
    assert_eq!(r["frame"].as_i64(), Some(start + 3));
    let pass = r["pass"].as_u64().unwrap();
    assert!(pass >= pass_before + 3, "{pass} after {pass_before}");
    assert_eq!(f.engine.view().pass, pass, "the last step's pass is published");
    assert_eq!(f.engine.view().time.unwrap().frame, start + 3);
    assert!(f.fail("cook.step", json!({"frames": 0})).contains("1 to 3600"));
    // Paused, a step cooks without moving the time.
    f.call("cook.play", json!({"playing": false}));
    assert_eq!(f.call("cook.step", json!({}))["frame"].as_i64(), Some(start + 3));
    f.call("cook.play", json!({}));
    // Back on the timer, the show goes on from there.
    f.call("cook.stepping", json!({"on": false}));
    eventually("the timer to move the clock", || f.engine.view().time.is_some_and(|t| t.frame > start + 4));
}

/// `chan.read` and `node.snapshot` take a component's outputs as `node.connect` does: by the
/// name of the output node inside, or without a name the first output of a kind they read.
#[test]
fn reading_a_component_reads_its_output_nodes() {
    let f = Fixture::new("read-component");
    let Some(gpu) = crate::testing::gpu() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    f.call("node.create", json!({"path": "/c", "kind": "comp.base"}));
    f.call("node.create", json!({"path": "/c/k", "kind": "chan.constant", "params": {"value0": 3.0}}));
    f.call("node.create", json!({"path": "/c/n", "kind": "tex.noise", "params": {"width": 16, "height": 8}}));
    f.call("node.create", json!({"path": "/c/picture", "kind": "tex.out"}));
    f.call("node.create", json!({"path": "/c/values", "kind": "chan.out"}));
    f.call("node.connect", json!({"from": "/c/k", "to": "/c/values"}));
    f.call("node.connect", json!({"from": "/c/n", "to": "/c/picture"}));

    for args in [json!({"path": "/c", "output": "values"}), json!({"path": "/c"})] {
        let read = f.call("chan.read", args);
        assert_eq!(read["channels"][0]["value"], 3.0, "{read}");
    }
    for args in [json!({"path": "/c", "output": "picture"}), json!({"path": "/c"})] {
        let r = f.call("node.snapshot", args);
        assert_eq!((r["width"].as_u64(), r["height"].as_u64()), (Some(16), Some(8)), "{r}");
    }
    let e = f.fail("chan.read", json!({"path": "/c", "output": "nope"}));
    assert!(e.contains("picture, values"), "{e}");
    assert!(f.fail("node.snapshot", json!({"path": "/c", "output": "values"})).contains("not a texture"));
    assert!(
        f.fail("table.read", json!({"path": "/c"})).contains("no Table output; outputs: picture, values")
    );
}

/// A wire from `out1` of a `tex.shader` is saved by the output's name and comes back after the
/// project is opened again; `node.info` shows the outputs wired or written, at least `out`.
#[test]
fn a_wire_from_a_second_shader_output_survives_save_and_open() {
    let f = Fixture::new("shader-outputs");
    for path in ["/a", "/b", "/c"] {
        f.call("node.create", json!({"path": path, "kind": "tex.shader"}));
    }
    f.call("node.connect", json!({"from": "/a", "output": "out1", "to": "/b", "input": "in1"}));
    let names = |path: &str| -> Vec<String> {
        let info = f.call("node.info", json!({"path": path}));
        info["outputs"].as_array().unwrap().iter().map(|o| o["name"].as_str().unwrap().to_string()).collect()
    };
    assert_eq!(names("/a"), ["out", "out1"]);
    assert_eq!(names("/c"), ["out"]);
    f.call("project.save", json!({}));
    assert!(f.file().contains(r#""in1": "a:out1""#), "{}", f.file());

    let first = f.engine.session().file().to_path_buf();
    let other = ScratchDir::unborn("engine-shader-outputs-b");
    f.call("project.new", json!({"dir": other.path()}));
    let dir = first.parent().unwrap().to_path_buf();
    f.call("project.open", json!({"dir": dir}));
    let info = f.call("node.info", json!({"path": "/b"}));
    assert_eq!(info["inputs"][1]["from"], "/a:out1", "{info}");
    assert_eq!(names("/a"), ["out", "out1"]);
}

/// A `mat.shader` keeps its file and the values of its file's params through save and open,
/// and draws with its program again after.
#[test]
fn a_material_shader_survives_save_and_open() {
    let f = Fixture::new("mat-shader");
    let Some(gpu) = warp() else { return };
    f.engine.attach_gpu(gpu).unwrap();
    std::fs::write(
        f.engine.session().dir().join("tint.wgsl"),
        "// @param tint color = [1, 0, 0, 1]
fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    o.color = vec4f(params.tint.rgb, 1.0);
    o.lighting = PN_UNLIT;
    return o;
}
",
    )
    .unwrap();
    for (path, kind, params) in [
        ("/box", "geo.primitive", json!({})),
        ("/look", "mat.shader", json!({"file": "tint.wgsl", "color": [0, 0, 1, 1], "tint": [0, 1, 0, 1]})),
        ("/on", "geo.assign_material", json!({})),
        ("/cam", "view.camera", json!({})),
        ("/r", "tex.render", json!({"width": 64, "height": 48})),
    ] {
        f.call("node.create", json!({"path": path, "kind": kind, "params": params}));
    }
    for (from, to, input) in [("/box", "/on", 0), ("/look", "/on", 1), ("/on", "/r", 0), ("/cam", "/r", 3)] {
        f.call("node.connect", json!({"from": from, "to": to, "input": input}));
    }
    // The program's green, not the plain blue it draws while compiling.
    let green = |f: &Fixture| {
        let deadline = Instant::now() + Duration::from_secs(60);
        loop {
            let r = f.call("node.snapshot", json!({"path": "/r"}));
            let max = r["stats"]["max"].as_array().cloned().unwrap_or_default();
            let at = |k: usize| max.get(k).and_then(Json::as_f64).unwrap_or(0.0);
            if at(1) > 0.9 && at(2) < 0.1 {
                return;
            }
            assert!(Instant::now() < deadline, "{r}");
            std::thread::sleep(Duration::from_millis(50));
        }
    };
    green(&f);
    f.call("project.save", json!({}));
    assert!(f.file().contains(r#""tint": "#), "{}", f.file());

    let first = f.engine.session().file().to_path_buf();
    let other = ScratchDir::unborn("engine-mat-shader-b");
    f.call("project.new", json!({"dir": other.path()}));
    let dir = first.parent().unwrap().to_path_buf();
    f.call("project.open", json!({"dir": dir}));
    green(&f);
    let info = f.call("node.info", json!({"path": "/look"}));
    assert_eq!(info["instance_params"][0]["name"], "tint", "{info}");
    let problems = f.call("node.list", json!({"problems": true}));
    assert_eq!(problems["nodes"].as_array().map_or(0, Vec::len), 0, "{problems}");
}
