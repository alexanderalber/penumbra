//! Several outputs of `tex.shader` on WARP: a struct of `@location`s writes `out` to `out3`,
//! downstream nodes read each, `iterations` feeds out<k> of a pass into in<k> of the next, the
//! node reports what it writes so the editor shows it, an output the shader does not write is
//! transparent black, `bypass` hands in<k> to out<k>, and too many bytes per pixel is a node
//! error.

use penumbra_core::Value;
use penumbra_gpu::Pixels;
use penumbra_graph::{Op, writes};

use super::{Rig, create, gpu, scratch};

/// Two pictures: red 0.25 at `out`, green 0.5 at `out1`.
const TWO: &str = "struct Out { @location(0) a: vec4f, @location(1) b: vec4f }
@fragment fn main(v: PnVertex) -> Out {
    return Out(vec4f(0.25, 0.0, 0.0, 1.0), vec4f(0.0, 0.5, 0.0, 1.0));
}";

/// Four pictures, the k-th of grey 0.125 * (k + 1).
const FOUR: &str = "struct Out { @location(0) a: vec4f, @location(1) b: vec4f, @location(2) c: vec4f, @location(3) d: vec4f }
@fragment fn main(v: PnVertex) -> Out {
    return Out(vec4f(0.125), vec4f(0.25), vec4f(0.375), vec4f(0.5));
}";

/// `out1` only, so `out` is the slot left out.
const GAP: &str = "struct Out { @location(1) b: vec4f }
@fragment fn main(v: PnVertex) -> Out { return Out(vec4f(0.75)); }";

/// One step of two coupled fields: `out` and `out1` each take from in0, in1 and in2.
const STEP: &str = "struct Out { @location(0) u: vec4f, @location(1) w: vec4f }
@fragment fn main(v: PnVertex) -> Out {
    let p = vec2i(floor(v.pos.xy));
    let u = textureLoad(in0, p, 0);
    let w = textureLoad(in1, p, 0);
    let s = textureLoad(in2, p, 0);
    return Out(u * 0.5 + w * 0.25 + s * 0.125, w * 0.75 - u * 0.125 + s.gbra * 0.0625);
}";

/// A 4 x 4 pattern that differs per pixel and channel.
const SEED: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    let p = floor(v.pos.xy);
    return vec4f(fract(p.x * 0.37), fract(p.y * 0.61), fract((p.x + p.y) * 0.13), 1.0);
}";

/// The pixel of in0.
const COPY: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    return textureLoad(in0, vec2i(floor(v.pos.xy)), 0);
}";

/// One output, as every shader before several outputs.
const ONE: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(0.5); }";

/// A fifth output, which no shader has.
const FIVE: &str = "struct Out { @location(0) a: vec4f, @location(4) e: vec4f }
@fragment fn main(v: PnVertex) -> Out { return Out(vec4f(1.0), vec4f(1.0)); }";

/// Three outputs: fine in 16f (24 bytes a pixel), too many in 32f (48).
const THREE: &str = "struct Out { @location(0) a: vec4f, @location(1) b: vec4f, @location(2) c: vec4f }
@fragment fn main(v: PnVertex) -> Out { return Out(vec4f(1.0), vec4f(1.0), vec4f(1.0)); }";

const FILES: &[(&str, &str)] = &[
    ("two.wgsl", TWO),
    ("four.wgsl", FOUR),
    ("gap.wgsl", GAP),
    ("step.wgsl", STEP),
    ("seed.wgsl", SEED),
    ("copy.wgsl", COPY),
    ("one.wgsl", ONE),
    ("five.wgsl", FIVE),
    ("three.wgsl", THREE),
];

fn shader(path: &str, file: &str, extra: &[(&str, Value)]) -> Op {
    let mut params = vec![
        ("file", Value::Text(file.into())),
        ("resolution", "custom".into()),
        ("width", Value::Int(4)),
        ("height", Value::Int(4)),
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

fn first(px: &Pixels) -> [f32; 4] {
    px.get(0, 0).unwrap()
}

#[test]
fn two_outputs_reach_the_nodes_wired_to_them() {
    let ops = [
        shader("/m", "two.wgsl", &[]),
        shader("/a", "copy.wgsl", &[]),
        shader("/b", "copy.wgsl", &[]),
        wire("/m", 0, "/a", 0),
        wire("/m", 1, "/b", 0),
    ];
    let Some((mut rig, _dir)) = setup("outputs_two", &ops) else { return };
    assert_eq!(first(&rig.pixels("/a")), [0.25, 0.0, 0.0, 1.0]);
    assert_eq!(first(&rig.pixels("/b")), [0.0, 0.5, 0.0, 1.0]);
    let status = rig.cooker.status(rig.id("/m")).unwrap();
    assert_eq!(status.writes, 0b11);
    assert!(status.error.is_none() && status.warning.is_none(), "{status:?}");
}

#[test]
fn four_outputs_in_16f_and_in_8_bit() {
    for format in ["16f", "8"] {
        let mut ops = vec![shader("/m", "four.wgsl", &[("format", format.into())])];
        for k in 0..4u32 {
            ops.push(shader(&format!("/c{k}"), "copy.wgsl", &[]));
            ops.push(wire("/m", k, &format!("/c{k}"), 0));
        }
        let Some((mut rig, _dir)) = setup(&format!("outputs_four_{format}"), &ops) else { return };
        for k in 0..4 {
            let want = 0.125 * (k + 1) as f32;
            let got = first(&rig.pixels(&format!("/c{k}")));
            // 8 bits keep about 1/255 of sRGB steps; 16f these values exactly.
            let tolerance = if format == "8" { 0.01 } else { 0.0 };
            assert!(got.iter().all(|c| (c - want).abs() <= tolerance), "{format} out{k}: {got:?}");
        }
        assert_eq!(rig.cooker.status(rig.id("/m")).unwrap().writes, 0b1111);
    }
}

/// `iterations` 3 on one node gives the bits of three chained nodes wired out -> in0 and
/// out1 -> in1, with in2 wired to the same seed in every pass.
#[test]
fn iterations_feed_out_k_into_in_k_like_a_chain() {
    const N: usize = 3;
    let mut chain = vec![shader("/seed", "seed.wgsl", &[])];
    for i in 0..N {
        let node = format!("/s{i}");
        chain.push(shader(&node, "step.wgsl", &[]));
        let (from, outs) =
            if i == 0 { ("/seed".to_string(), [0, 0]) } else { (format!("/s{}", i - 1), [0, 1]) };
        chain.push(wire(&from, outs[0], &node, 0));
        chain.push(wire(&from, outs[1], &node, 1));
        chain.push(wire("/seed", 0, &node, 2));
    }
    let last = format!("/s{}", N - 1);
    chain.push(shader("/u", "copy.wgsl", &[]));
    chain.push(shader("/w", "copy.wgsl", &[]));
    chain.push(wire(&last, 0, "/u", 0));
    chain.push(wire(&last, 1, "/w", 0));
    let Some((mut rig, _dir)) = setup("outputs_chain", &chain) else { return };
    let (chain_u, chain_w) = (rig.pixels("/u"), rig.pixels("/w"));

    let one = [
        shader("/seed", "seed.wgsl", &[]),
        shader("/s", "step.wgsl", &[("iterations", Value::Int(N as i64))]),
        wire("/seed", 0, "/s", 0),
        wire("/seed", 0, "/s", 1),
        wire("/seed", 0, "/s", 2),
        shader("/u", "copy.wgsl", &[]),
        shader("/w", "copy.wgsl", &[]),
        wire("/s", 0, "/u", 0),
        wire("/s", 1, "/w", 0),
    ];
    let Some((mut rig, _dir)) = setup("outputs_iterated", &one) else { return };
    let (one_u, one_w) = (rig.pixels("/u"), rig.pixels("/w"));
    assert_eq!(chain_u.data, one_u.data);
    assert_eq!(chain_w.data, one_w.data);
    // The second field took part: it differs from the first.
    assert_ne!(one_u.data, one_w.data);
}

#[test]
fn a_single_output_shader_shows_and_makes_one_output() {
    let ops = [shader("/m", "one.wgsl", &[]), shader("/a", "copy.wgsl", &[]), wire("/m", 0, "/a", 0)];
    let Some((mut rig, _dir)) = setup("outputs_one", &ops) else { return };
    assert_eq!(first(&rig.pixels("/a")), [0.5; 4]);
    let id = rig.id("/m");
    assert_eq!(rig.cooker.status(id).unwrap().writes, 1);
    // Nothing reads out1 to out3, so the node makes nothing for them.
    for k in 1..4 {
        let out = rig.cooker.output(penumbra_graph::Port { node: id, output: k }).unwrap();
        assert!(out.is_skipped(), "out{k}");
    }
    let desc = rig.types.desc("tex.shader").unwrap();
    assert_eq!(
        desc.outputs.iter().map(|o| o.name.as_str()).collect::<Vec<_>>(),
        ["out", "out1", "out2", "out3"]
    );
    // The editor's rule: up to the highest output written or wired, at least `out`.
    let shown = |mask: u64| desc.shown_outputs(|o| writes(mask, o));
    assert_eq!(shown(0), [0]);
    assert_eq!(shown(1), [0]);
    assert_eq!(shown(0b11), [0, 1]);
    assert_eq!(shown(0b1001), [0, 1, 2, 3], "a gap stays shown");
}

/// A wire from an output the shader does not write reads transparent black; so does `out`
/// of a shader that writes `out1` only.
#[test]
fn an_output_the_shader_does_not_write_is_transparent_black() {
    let ops = [
        shader("/m", "one.wgsl", &[]),
        shader("/a", "copy.wgsl", &[]),
        wire("/m", 2, "/a", 0),
        shader("/g", "gap.wgsl", &[]),
        shader("/b", "copy.wgsl", &[]),
        shader("/c", "copy.wgsl", &[]),
        wire("/g", 0, "/b", 0),
        wire("/g", 1, "/c", 0),
    ];
    let Some((mut rig, _dir)) = setup("outputs_unwritten", &ops) else { return };
    assert_eq!(first(&rig.pixels("/a")), [0.0; 4]);
    assert_eq!(first(&rig.pixels("/b")), [0.0; 4]);
    assert_eq!(first(&rig.pixels("/c")), [0.75; 4]);
    assert_eq!(rig.cooker.status(rig.id("/g")).unwrap().writes, 0b10);
}

#[test]
fn bypass_hands_each_input_to_its_output() {
    let ops = [
        shader("/x", "one.wgsl", &[]),
        shader("/y", "two.wgsl", &[]),
        shader("/m", "two.wgsl", &[("bypass", Value::Bool(true))]),
        wire("/x", 0, "/m", 0),
        wire("/y", 1, "/m", 1),
        shader("/a", "copy.wgsl", &[]),
        shader("/b", "copy.wgsl", &[]),
        shader("/c", "copy.wgsl", &[]),
        wire("/m", 0, "/a", 0),
        wire("/m", 1, "/b", 0),
        wire("/m", 2, "/c", 0),
    ];
    let Some((mut rig, _dir)) = setup("outputs_bypass", &ops) else { return };
    assert_eq!(first(&rig.pixels("/a")), [0.5; 4], "out is in0");
    assert_eq!(first(&rig.pixels("/b")), [0.0, 0.5, 0.0, 1.0], "out1 is in1");
    assert_eq!(first(&rig.pixels("/c")), [0.0; 4], "in2 is unwired: transparent black");
}

#[test]
fn a_bypassed_shader_waits_for_a_picture_on_its_way() {
    // The shader has compiled before anything is wired to it. Each picture it gets later comes
    // from a node made in the same edit, whose compile cannot be done in the pass that starts it.
    let ops = [shader("/m", "two.wgsl", &[("bypass", Value::Bool(true))]), shader("/b", "copy.wgsl", &[])];
    let Some((mut rig, _dir)) = setup("outputs_bypass_late", &ops) else { return };
    assert_eq!(first(&rig.pixels("/m")), [0.25, 0.0, 0.0, 1.0], "in0 is unwired: the shader's own");
    let results = |rig: &Rig| rig.cooker.status(rig.id("/m")).unwrap().version;

    let before = results(&rig);
    rig.edit(&[shader("/x", "one.wgsl", &[]), wire("/x", 0, "/m", 0)]);
    rig.cook("/m");
    assert_eq!(results(&rig), before, "in0 is still compiling");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    while results(&rig) == before {
        assert!(std::time::Instant::now() < deadline, "in0 never arrived");
        std::thread::sleep(std::time::Duration::from_millis(1));
        rig.cook("/m");
    }
    assert_eq!(first(&rig.pixels("/m")), [0.5; 4], "the first result after that is in0");

    // in1 counts only while something reads out1.
    let before = results(&rig);
    rig.edit(&[shader("/y", "two.wgsl", &[]), wire("/y", 1, "/m", 1), wire("/m", 1, "/b", 0)]);
    rig.cook("/b");
    assert_eq!(results(&rig), before, "in1 is still compiling");
    assert_eq!(first(&rig.pixels("/b")), [0.0, 0.5, 0.0, 1.0]);
}

fn error_of(rig: &mut Rig, path: &str) -> String {
    let id = rig.id(path);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    loop {
        rig.cook(path);
        if let Some(e) = rig.cooker.status(id).unwrap().error {
            return e;
        }
        assert!(std::time::Instant::now() < deadline, "{path} never failed");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
}

#[test]
fn too_many_outputs_are_a_node_error() {
    let ops = [shader("/five", "five.wgsl", &[])];
    let Some((mut rig, _dir)) = setup("outputs_five", &ops) else { return };
    let e = error_of(&mut rig, "/five");
    assert!(e.contains("@location(4)") && e.contains("@location(0) to @location(3)"), "{e}");

    // Three outputs fit in 16f; in 32f they need 48 bytes a pixel of the 32 wgpu allows.
    let ops = [shader("/three", "three.wgsl", &[])];
    let Some((mut rig, _dir)) = setup("outputs_three_16f", &ops) else { return };
    assert_eq!(first(&rig.pixels("/three")), [1.0; 4]);
    if !rig.gpu.float_targets() {
        return;
    }
    let ops = [shader("/three", "three.wgsl", &[("format", "32f".into())])];
    let Some((mut rig, _dir)) = setup("outputs_three_32f", &ops) else { return };
    let e = error_of(&mut rig, "/three");
    assert!(e.contains("3 outputs in format 32f need 48 bytes") && e.contains("2 outputs in 32f"), "{e}");
}
