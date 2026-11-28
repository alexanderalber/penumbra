//! Compute shaders in `tex.shader` on WARP: a `@compute` `main` writes its outputs with
//! `textureStore` anywhere, everything it does not write is transparent black, several outputs
//! work as in fragment mode, `// @dispatch` runs one invocation per texel of an input or a fixed
//! count, `iterations` feeds out<k> into in<k> with the outputs cleared every pass, 8 bits go
//! through a half-float copy, 32f keeps its precision, mistakes are node errors, and a file
//! switches between fragment and compute on save.

use std::time::{Duration, Instant};

use penumbra_core::Value;
use penumbra_gpu::{BYTE_FORMAT, FLOAT_FORMAT, FORMAT, Pixels, Tex};
use penumbra_graph::{Op, Port};

use super::{Rig, create, gpu, scratch};

/// Two points: red at (1, 2), green at (3, 0), written by the first invocation only. The pixel
/// at (0, 3) holds the grid, to show it is the output's size.
const SCATTER: &str = "// @param red float = 1
@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy >= pn.grid)) { return; }
    if (all(id.xy == vec2u(0u))) {
        textureStore(out0, vec2i(1, 2), vec4f(params.red, 0.0, 0.0, 1.0));
        textureStore(out0, vec2i(3, 0), vec4f(0.0, 1.0, 0.0, 1.0));
        textureStore(out0, vec2i(0, 3), vec4f(f32(pn.grid.x), f32(pn.grid.y), 0.0, 1.0));
    }
}";

/// Stores just outside every edge of the picture, and one inside.
const EDGES: &str = "@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy != vec2u(0u))) { return; }
    let n = vec2i(pn.grid);
    textureStore(out0, vec2i(-1, 0), vec4f(1.0));
    textureStore(out0, vec2i(0, -1), vec4f(1.0));
    textureStore(out0, vec2i(n.x, 0), vec4f(1.0));
    textureStore(out0, vec2i(0, n.y), vec4f(1.0));
    textureStore(out0, n, vec4f(1.0));
    textureStore(out0, vec2i(2, 2), vec4f(0.5));
}";

/// out0 and out2, out1 left out.
const TWO: &str = "@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy >= pn.grid)) { return; }
    textureStore(out0, vec2i(id.xy), vec4f(0.25));
    textureStore(out2, vec2i(id.xy), vec4f(0.75));
}";

/// Positions in pixels, one per texel of a 3 x 1 picture: (1, 1), (2, 3), (0, 2).
const POSITIONS: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    let i = i32(v.pos.x);
    if (i == 0) { return vec4f(1.0, 1.0, 0.0, 1.0); }
    if (i == 1) { return vec4f(2.0, 3.0, 0.0, 1.0); }
    return vec4f(0.0, 2.0, 0.0, 1.0);
}";

/// One white pixel per texel of in0, at the position it holds.
const SPLAT: &str = "// @dispatch in0
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy >= pn.grid)) { return; }
    let p = textureLoad(in0, vec2i(id.xy), 0);
    textureStore(out0, vec2i(p.xy), vec4f(1.0));
}";

/// Three invocations, each a pixel of the bottom row.
const COUNT: &str = "// @dispatch 3
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (id.x >= pn.grid.x) { return; }
    textureStore(out0, vec2i(i32(id.x), 3), vec4f(1.0));
}";

/// out0 adds 0.25 to in0 everywhere; out1 is one pixel at (pass, 0), whatever in1 holds.
const STEP: &str = "@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy >= pn.grid)) { return; }
    let p = vec2i(id.xy);
    textureStore(out0, p, textureLoad(in0, p, 0) + vec4f(0.25));
    if (all(id.xy == vec2u(u32(pn.iteration), 0u))) {
        textureStore(out1, p, vec4f(1.0) + textureLoad(in1, p, 0) * 0.0);
    }
}";

/// A value 16f rounds away: 1 + 2^-13.
const FINE: &str = "@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy >= pn.grid)) { return; }
    textureStore(out0, vec2i(id.xy), vec4f(1.0 + 1.0 / 8192.0));
}";

/// The pixel of in0, as a fragment shader.
const COPY: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    return textureLoad(in0, vec2i(floor(v.pos.xy)), 0);
}";

const SAMPLES: &str = "@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) {
    textureStore(out0, vec2i(id.xy), textureSample(in0, pn_clamp, vec2f(0.5)));
}";

const HUGE_GROUP: &str = "@compute @workgroup_size(2048)
fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(out0, vec2i(id.xy), vec4f(1.0)); }";

const DEEP_GROUP: &str = "@compute @workgroup_size(4, 4, 4)
fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(out0, vec2i(id.xy), vec4f(1.0)); }";

const NO_OUTPUT: &str = "@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) id: vec3u) { let x = pn.grid; }";

const FRAGMENT_DISPATCH: &str = "// @dispatch in0
@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(1.0); }";

/// 2^24 invocations in workgroups of one: far more workgroups than a GPU dispatches.
const TOO_MANY: &str = "// @dispatch 16777216
@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3u) { textureStore(out0, vec2i(0), vec4f(1.0)); }";

const FILES: &[(&str, &str)] = &[
    ("scatter.wgsl", SCATTER),
    ("two.wgsl", TWO),
    ("edges.wgsl", EDGES),
    ("positions.wgsl", POSITIONS),
    ("splat.wgsl", SPLAT),
    ("count.wgsl", COUNT),
    ("step.wgsl", STEP),
    ("fine.wgsl", FINE),
    ("copy.wgsl", COPY),
    ("samples.wgsl", SAMPLES),
    ("huge_group.wgsl", HUGE_GROUP),
    ("deep_group.wgsl", DEEP_GROUP),
    ("no_output.wgsl", NO_OUTPUT),
    ("fragment_dispatch.wgsl", FRAGMENT_DISPATCH),
    ("too_many.wgsl", TOO_MANY),
];

fn shader(path: &str, file: &str, size: (i64, i64), extra: &[(&str, Value)]) -> Op {
    let mut params = vec![
        ("file", Value::Text(file.into())),
        ("resolution", "custom".into()),
        ("width", Value::Int(size.0)),
        ("height", Value::Int(size.1)),
    ];
    params.extend(extra.iter().cloned());
    create(path, "tex.shader", &params)
}

fn wire(from: &str, output: u32, to: &str, input: u32) -> Op {
    Op::Connect { from: from.parse().unwrap(), output, to: to.parse().unwrap(), input }
}

fn setup(name: &str, ops: &[Op]) -> Option<(Rig, penumbra_core::scratch::ScratchDir)> {
    let gpu = gpu()?;
    let dir = scratch(name);
    for (file, text) in FILES {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let rig = Rig::new(gpu, Some(&dir), ops);
    Some((rig, dir))
}

/// The pixels other than `set` are transparent black.
fn only(px: &Pixels, set: &[(u32, u32)]) {
    for y in 0..px.height {
        for x in 0..px.width {
            if !set.contains(&(x, y)) {
                assert_eq!(px.get(x, y), Some([0.0; 4]), "({x}, {y})");
            }
        }
    }
}

fn error_of(rig: &mut Rig, path: &str) -> String {
    let id = rig.id(path);
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook(path);
        if let Some(e) = rig.cooker.status(id).unwrap().error {
            return e;
        }
        assert!(Instant::now() < deadline, "{path} never failed");
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_compute_shader_writes_exactly_the_pixels_it_stores() {
    let ops = [shader("/s", "scatter.wgsl", (4, 4), &[])];
    let Some((mut rig, _dir)) = setup("compute_scatter", &ops) else { return };
    let tex = rig.cook_until_new("/s", 0);
    assert_eq!(tex.format(), FORMAT);
    let px = rig.gpu.read(&tex).unwrap();
    assert_eq!(px.get(1, 2), Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(px.get(3, 0), Some([0.0, 1.0, 0.0, 1.0]));
    assert_eq!(px.get(0, 3), Some([4.0, 4.0, 0.0, 1.0]), "pn.grid is the output's size");
    only(&px, &[(1, 2), (3, 0), (0, 3)]);
    let s = rig.cooker.status(rig.id("/s")).unwrap();
    assert_eq!(s.writes, 1);
    assert!(s.error.is_none() && s.warning.is_none(), "{s:?}");
    // Cooked again, into textures of the ring that held earlier pictures: still cleared.
    for red in [0.5, 0.25, 0.125] {
        let v = rig.version("/s");
        rig.edit(&[super::set("/s.red", Value::Float(red))]);
        let tex = rig.cook_until_new("/s", v);
        let px = rig.gpu.read(&tex).unwrap();
        assert_eq!(px.get(1, 2), Some([red as f32, 0.0, 0.0, 1.0]));
        only(&px, &[(1, 2), (3, 0), (0, 3)]);
    }
}

#[test]
fn a_store_outside_the_picture_writes_nothing() {
    let ops = [shader("/s", "edges.wgsl", (4, 4), &[])];
    let Some((mut rig, _dir)) = setup("compute_edges", &ops) else { return };
    let px = rig.pixels("/s");
    assert_eq!(px.get(2, 2), Some([0.5; 4]));
    only(&px, &[(2, 2)]);
}

#[test]
fn several_outputs_and_the_one_left_out() {
    let ops = [
        shader("/m", "two.wgsl", (4, 4), &[]),
        shader("/a", "copy.wgsl", (4, 4), &[]),
        shader("/b", "copy.wgsl", (4, 4), &[]),
        shader("/c", "copy.wgsl", (4, 4), &[]),
        wire("/m", 0, "/a", 0),
        wire("/m", 1, "/b", 0),
        wire("/m", 2, "/c", 0),
    ];
    let Some((mut rig, _dir)) = setup("compute_outputs", &ops) else { return };
    assert_eq!(rig.pixels("/a").get(3, 3), Some([0.25; 4]));
    assert_eq!(rig.pixels("/b").get(3, 3), Some([0.0; 4]), "out1 is not written");
    assert_eq!(rig.pixels("/c").get(3, 3), Some([0.75; 4]));
    assert_eq!(rig.cooker.status(rig.id("/m")).unwrap().writes, 0b101);
}

#[test]
fn dispatch_over_an_input_or_a_count() {
    let ops = [
        shader("/pos", "positions.wgsl", (3, 1), &[]),
        shader("/s", "splat.wgsl", (4, 4), &[]),
        wire("/pos", 0, "/s", 0),
        shader("/n", "count.wgsl", (4, 4), &[]),
    ];
    let Some((mut rig, _dir)) = setup("compute_dispatch", &ops) else { return };
    let px = rig.pixels("/s");
    for p in [(1, 1), (2, 3), (0, 2)] {
        assert_eq!(px.get(p.0, p.1), Some([1.0; 4]), "{p:?}");
    }
    only(&px, &[(1, 1), (2, 3), (0, 2)]);
    let px = rig.pixels("/n");
    only(&px, &[(0, 3), (1, 3), (2, 3)]);
    assert_eq!(px.get(2, 3), Some([1.0; 4]));

    // Without the input there is nothing to dispatch over: transparent black, no error.
    rig.edit(&[Op::Disconnect { to: "/s".parse().unwrap(), input: 0 }]);
    let v = rig.version("/s");
    let tex = rig.cook_until_new("/s", v);
    let px = rig.gpu.read(&tex).unwrap();
    only(&px, &[]);
    assert!(rig.cooker.status(rig.id("/s")).unwrap().error.is_none());
}

#[test]
fn iterations_feed_out_k_into_in_k_and_clear_every_pass() {
    let ops = [
        shader("/s", "step.wgsl", (4, 4), &[("iterations", Value::Int(3))]),
        shader("/b", "copy.wgsl", (4, 4), &[]),
        wire("/s", 1, "/b", 0),
    ];
    let Some((mut rig, _dir)) = setup("compute_iterations", &ops) else { return };
    let px = rig.pixels("/s");
    assert_eq!(px.get(0, 0), Some([0.75; 4]), "three passes of + 0.25");
    assert_eq!(px.get(3, 3), Some([0.75; 4]));
    // out1 of the last pass: only its own pixel, the earlier passes' are cleared.
    let px = rig.pixels("/b");
    assert_eq!(px.get(2, 0), Some([1.0; 4]));
    only(&px, &[(2, 0)]);
}

#[test]
fn eight_bits_go_through_a_copy_and_32f_keeps_its_precision() {
    let ops = [
        shader("/b", "scatter.wgsl", (4, 4), &[("format", "8".into())]),
        shader("/f", "fine.wgsl", (4, 4), &[("format", "32f".into())]),
        shader("/h", "fine.wgsl", (4, 4), &[]),
    ];
    let Some((mut rig, _dir)) = setup("compute_formats", &ops) else { return };
    let tex = rig.cook_until_new("/b", 0);
    assert_eq!(tex.format(), BYTE_FORMAT);
    let px = rig.gpu.read(&tex).unwrap();
    assert_eq!(px.get(1, 2), Some([1.0, 0.0, 0.0, 1.0]));
    assert_eq!(px.get(0, 3), Some([1.0, 1.0, 0.0, 1.0]), "8 bits clip the grid to 1");
    only(&px, &[(1, 2), (3, 0), (0, 3)]);
    let s = rig.cooker.status(rig.id("/b")).unwrap();
    assert!(s.error.is_none() && s.warning.is_none(), "{s:?}");

    let tex = rig.cook_until_new("/h", 0);
    let half = rig.gpu.read(&tex).unwrap();
    assert_eq!(half.get(0, 0), Some([1.0; 4]), "16f rounds 1 + 2^-13 to 1");
    if !rig.gpu.float_targets() {
        return;
    }
    let tex = rig.cook_until_new("/f", 0);
    assert_eq!(tex.format(), FLOAT_FORMAT);
    let px = rig.gpu.read(&tex).unwrap();
    assert_eq!(px.get(2, 2), Some([1.0 + 1.0 / 8192.0; 4]));
}

#[test]
fn mistakes_are_node_errors() {
    let ops = [
        shader("/samples", "samples.wgsl", (4, 4), &[]),
        shader("/huge", "huge_group.wgsl", (4, 4), &[]),
        shader("/deep", "deep_group.wgsl", (4, 4), &[]),
        shader("/none", "no_output.wgsl", (4, 4), &[]),
        shader("/fragment", "fragment_dispatch.wgsl", (4, 4), &[]),
        shader("/many", "too_many.wgsl", (4, 4), &[]),
    ];
    let Some((mut rig, _dir)) = setup("compute_errors", &ops) else { return };
    let e = error_of(&mut rig, "/samples");
    assert!(
        e.contains("Line 3 calls textureSample.")
            && e.contains("textureSampleLevel(t, s, uv, 0.0) or textureLoad"),
        "{e}"
    );
    let e = error_of(&mut rig, "/huge");
    assert!(e.contains("@workgroup_size(2048, 1, 1)") && e.contains("at most"), "{e}");
    let e = error_of(&mut rig, "/deep");
    assert!(e.contains("third size is 1"), "{e}");
    let e = error_of(&mut rig, "/none");
    assert!(e.contains("writes no output") && e.contains("textureStore(out0"), "{e}");
    let e = error_of(&mut rig, "/fragment");
    assert!(e.contains("`// @dispatch` is for compute shaders"), "{e}");
    let e = error_of(&mut rig, "/many");
    assert!(e.contains("16777216 x 1 invocations") && e.contains("workgroups"), "{e}");
}

/// Cooks `/s` until a reload has given it a compute shader (`compute`) or a fragment shader:
/// until then the last version runs.
fn until(rig: &mut Rig, after: u64, compute: bool) -> Tex {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let tex = rig.cook_until_new_after_reload("/s", after);
        if tex.is_storage() == compute {
            return tex;
        }
        assert!(Instant::now() < deadline, "the reload did not arrive");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn a_file_switches_between_fragment_and_compute() {
    let red = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(1.0, 0.0, 0.0, 1.0); }";
    let ops = [shader("/s", "s.wgsl", (4, 4), &[])];
    let Some(gpu) = gpu() else { return };
    let dir = scratch("compute_switch");
    let file = dir.join("s.wgsl");
    std::fs::write(&file, red).unwrap();
    let mut rig = Rig::new(gpu, Some(&dir), &ops);
    assert_eq!(rig.pixels("/s").get(3, 3), Some([1.0, 0.0, 0.0, 1.0]));

    let v = rig.version("/s");
    std::fs::write(&file, SCATTER).unwrap();
    let tex = until(&mut rig, v, true);
    let px = rig.gpu.read(&tex).unwrap();
    only(&px, &[(1, 2), (3, 0), (0, 3)]);

    // A broken compute version keeps the last good one running, with the message as a warning.
    std::fs::write(&file, "@compute @workgroup_size(8, 8) fn main() { textureStore(out0, vec2i(0), oops); }")
        .unwrap();
    let id = rig.id("/s");
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        rig.cook("/s");
        let s = rig.cooker.status(id).unwrap();
        if let Some(w) = s.warning {
            assert!(w.contains("s.wgsl:1") && w.contains("last version that compiled"), "{w}");
            assert!(s.error.is_none());
            break;
        }
        assert!(Instant::now() < deadline, "the broken shader was not noticed");
        std::thread::sleep(Duration::from_millis(20));
    }
    let out: Tex = rig.cooker.output(Port { node: id, output: 0 }).unwrap().get::<Tex>().cloned().unwrap();
    only(&rig.gpu.read(&out).unwrap(), &[(1, 2), (3, 0), (0, 3)]);

    let v = rig.version("/s");
    std::fs::write(&file, red).unwrap();
    let tex = until(&mut rig, v, false);
    assert_eq!(rig.gpu.read(&tex).unwrap().get(0, 0), Some([1.0, 0.0, 0.0, 1.0]));
}
