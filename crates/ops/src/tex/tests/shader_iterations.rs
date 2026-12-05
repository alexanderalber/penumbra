//! `iterations` on `tex.shader` on WARP: N passes equal N chained nodes, 1 is one pass, the
//! passes know their number, hostile counts are clamped, the size rule with `custom`, a bound
//! count; `format` 32f through every pass, with its fallback to 16f; `bypass`, which runs
//! no pass and holds a loop where it stands; and a loop that a `tex.feedback` runs several times
//! per frame.

use penumbra_core::Value;
use penumbra_gpu::Pixels;
use penumbra_graph::Op;

use super::{Rig, connect, create, gpu, scratch};

/// A 16 x 8 pattern that differs in every pixel and channel.
const SEED: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { \
    let p = floor(v.pos.xy); \
    return vec4f(fract(p.x * 0.37), fract(p.y * 0.61), fract((p.x + p.y) * 0.13), 1.0); }";

/// One step of something simulation-like: neighbours, a second input and a param.
const STEP: &str = "// @param gain float = 0.5
@fragment fn main(v: PnVertex) -> @location(0) vec4f {
    let size = vec2i(textureDimensions(in0));
    let p = vec2i(floor(v.pos.xy));
    let c = textureLoad(in0, clamp(p, vec2i(0), size - 1), 0);
    let l = textureLoad(in0, clamp(p - vec2i(1, 0), vec2i(0), size - 1), 0);
    let r = textureLoad(in0, clamp(p + vec2i(1, 0), vec2i(0), size - 1), 0);
    let s = textureLoad(in1, clamp(p, vec2i(0), vec2i(textureDimensions(in1)) - 1), 0);
    return vec4f(c.rgb * params.gain + (l.rgb + r.rgb) * 0.2 + s.rgb * 0.1 + c.gbr * c.gbr * 0.1, 1.0);
}
";

/// Red counts the passes, green and blue are the pass's number and the count, alpha in0's width.
const COUNT: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { \
    let n = textureLoad(in0, vec2i(0), 0).r + 1.0; \
    return vec4f(n, f32(pn.iteration), f32(pn.iterations), f32(textureDimensions(in0).x)); }";

fn seed() -> Op {
    create(
        "/seed",
        "tex.shader",
        &[
            ("file", "seed.wgsl".into()),
            ("resolution", "custom".into()),
            ("width", Value::Int(16)),
            ("height", Value::Int(8)),
        ],
    )
}

fn step(path: &str, iterations: i64) -> Op {
    create(
        path,
        "tex.shader",
        &[("file", "step.wgsl".into()), ("gain", Value::Float(0.45)), ("iterations", Value::Int(iterations))],
    )
}

/// Runs `ops` in a scratch directory with the three shaders and reads `path`.
fn run(name: &str, ops: &[Op], path: &str) -> Option<Pixels> {
    let gpu = gpu()?;
    let dir = scratch(name);
    std::fs::write(dir.join("seed.wgsl"), SEED).unwrap();
    std::fs::write(dir.join("step.wgsl"), STEP).unwrap();
    std::fs::write(dir.join("count.wgsl"), COUNT).unwrap();
    let mut rig = Rig::new(gpu, Some(&dir), ops);
    Some(rig.pixels(path))
}

fn count(iterations: Value, size: Option<(i64, i64)>) -> Op {
    let mut params = vec![("file", "count.wgsl".into()), ("iterations", iterations)];
    if let Some((w, h)) = size {
        params.extend([("resolution", "custom".into()), ("width", Value::Int(w)), ("height", Value::Int(h))]);
    }
    create("/count", "tex.shader", &params)
}

#[test]
fn iterations_equal_a_chain_of_nodes() {
    const N: usize = 5;
    let mut chain = vec![seed()];
    for i in 0..N {
        chain.push(step(&format!("/s{i}"), 1));
        let from = if i == 0 { "/seed".to_string() } else { format!("/s{}", i - 1) };
        chain.push(connect(&from, &format!("/s{i}"), 0));
        chain.push(connect("/seed", &format!("/s{i}"), 1));
    }
    let Some(chained) = run("iter_chain", &chain, &format!("/s{}", N - 1)) else { return };
    let one = [seed(), step("/s", N as i64), connect("/seed", "/s", 0), connect("/seed", "/s", 1)];
    let Some(iterated) = run("iter_one", &one, "/s") else { return };
    assert_eq!((iterated.width, iterated.height), (16, 8));
    // The same passes on the same GPU: the same bits.
    assert_eq!(chained.data, iterated.data);
    // And the passes did something: one step alone differs.
    let single = [seed(), step("/s", 1), connect("/seed", "/s", 0), connect("/seed", "/s", 1)];
    let Some(once) = run("iter_once", &single, "/s") else { return };
    assert_ne!(once.data, iterated.data);
}

#[test]
fn one_iteration_is_one_pass_and_passes_know_their_number() {
    let Some(px) = run("iter_1", &[count(Value::Int(1), None)], "/count") else { return };
    // Unconnected in0 reads 0: one pass adds 1; pass 0 of 1; in0 is the 1 x 1 stand-in.
    assert_eq!(px.get(0, 0), Some([1.0, 0.0, 1.0, 1.0]));
    let Some(px) = run("iter_4", &[count(Value::Int(4), None)], "/count") else { return };
    assert_eq!(px.get(0, 0).map(|p| [p[0], p[1], p[2]]), Some([4.0, 3.0, 4.0]));
}

#[test]
fn hostile_iteration_counts_are_clamped() {
    for (name, n, want) in [("iter_zero", 0, 1.0), ("iter_negative", -7, 1.0), ("iter_huge", 1_000_000, 64.0)]
    {
        let Some(px) = run(name, &[count(Value::Int(n), None)], "/count") else { return };
        assert_eq!(px.get(0, 0).map(|p| [p[0], p[2]]), Some([want, want]), "{name}");
    }
}

#[test]
fn with_custom_size_later_passes_read_the_output_size() {
    // in0 is 16 x 8, the output 4 x 2.
    let ops = |n: i64| [seed(), count(Value::Int(n), Some((4, 2))), connect("/seed", "/count", 0)];
    let Some(px) = run("iter_size_1", &ops(1), "/count") else { return };
    assert_eq!((px.width, px.height), (4, 2));
    assert_eq!(px.get(0, 0).map(|p| p[3]), Some(16.0));
    let Some(px) = run("iter_size_3", &ops(3), "/count") else { return };
    assert_eq!((px.width, px.height), (4, 2));
    assert_eq!(px.get(0, 0).map(|p| p[3]), Some(4.0));
}

/// A shader of a custom size whose in0 comes from a node that failed still draws, from the
/// empty stand-in, which is 1 pixel wide.
#[test]
fn with_custom_size_a_failed_in0_reads_as_the_stand_in() {
    let broken = create("/seed", "tex.shader", &[("file", Value::Text("missing.wgsl".into()))]);
    let ops = [broken, count(Value::Int(1), Some((4, 2))), connect("/seed", "/count", 0)];
    let Some(px) = run("iter_size_failed", &ops, "/count") else { return };
    assert_eq!((px.width, px.height), (4, 2));
    assert_eq!(px.get(0, 0).map(|p| p[3]), Some(1.0));
}

/// `iterations` is a number param like any other: a channel bound to it sets the passes per
/// cook, and a new value of the channel takes effect at the next cook.
#[test]
fn iterations_follow_a_bound_channel() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_bound");
    std::fs::write(dir.join("count.wgsl"), COUNT).unwrap();
    let bind = Op::Bind {
        param: penumbra_core::ParamPath::parse("/count.iterations").unwrap(),
        component: None,
        from: "/k".parse().unwrap(),
        channel: None,
        cell: None,
        format: None,
        from_param: None,
    };
    let ops =
        [create("/k", "chan.constant", &[("value0", Value::Float(7.0))]), count(Value::Int(2), None), bind];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let px = rig.pixels("/count");
    assert_eq!(px.get(0, 0).map(|p| [p[0], p[2]]), Some([7.0, 7.0]));
    let before = rig.version("/count");
    rig.edit(&[super::set("/k.value0", Value::Float(3.0))]);
    let tex = rig.cook_until_new("/count", before);
    let px = gpu.read(&tex).unwrap();
    assert_eq!(px.get(0, 0).map(|p| [p[0], p[2]]), Some([3.0, 3.0]));
    // Out of range, as a channel may well go: held to 1 to 64 like a typed value.
    let before = rig.version("/count");
    rig.edit(&[super::set("/k.value0", Value::Float(500.0))]);
    let tex = rig.cook_until_new("/count", before);
    assert_eq!(gpu.read(&tex).unwrap().get(0, 0).map(|p| p[2]), Some(64.0));
}

/// Adds 1/8192 to red: a step half floats lose above 1.
const NUDGE: &str = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {     return textureLoad(in0, vec2i(v.pos.xy), 0) + vec4f(1.0 / 8192.0, 0.0, 0.0, 0.0); }";

fn nudge(format: &str) -> [Op; 3] {
    [
        create(
            "/one",
            "tex.constant",
            &[("width", Value::Int(4)), ("height", Value::Int(2)), ("color", Value::Vec4([1.0; 4]))],
        ),
        create(
            "/n",
            "tex.shader",
            &[("file", "nudge.wgsl".into()), ("iterations", Value::Int(6)), ("format", format.into())],
        ),
        connect("/one", "/n", 0),
    ]
}

#[test]
fn format_32f_keeps_every_pass_in_32_bit_floats() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_float");
    std::fs::write(dir.join("nudge.wgsl"), NUDGE).unwrap();
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &nudge("32f"));
    let tex = rig.cook_until_new("/n", 0);
    assert_eq!(tex.format(), penumbra_gpu::FLOAT_FORMAT);
    assert_eq!(tex.bytes(), 4 * 2 * 16);
    let red = gpu.read(&tex).unwrap().get(0, 0).unwrap()[0];
    assert_eq!(red, 1.0 + 6.0 / 8192.0, "six passes, none rounded");
    // Back to 16f: a new compile, and the output is half floats again, every step lost.
    let before = rig.version("/n");
    rig.edit(&[super::set("/n.format", "16f".into())]);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
    let tex = loop {
        let t = rig.cook_until_new("/n", before);
        if t.format() == penumbra_gpu::FORMAT {
            break t;
        }
        assert!(std::time::Instant::now() < deadline, "the 16f pass never came");
    };
    assert_eq!(gpu.read(&tex).unwrap().get(0, 0).unwrap()[0], 1.0);
    let s = rig.cooker.status(rig.id("/n")).unwrap();
    assert!(s.warning.is_none() && s.error.is_none(), "{s:?}");
}

#[test]
fn format_32f_falls_back_to_16f_with_a_warning_without_float_filtering() {
    let Ok(gpu) = penumbra_gpu::Gpu::headless_without_float_filtering(penumbra_gpu::AdapterChoice::Software)
    else {
        return;
    };
    let dir = scratch("iter_float_fallback");
    std::fs::write(dir.join("nudge.wgsl"), NUDGE).unwrap();
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &nudge("32f"));
    let tex = rig.cook_until_new("/n", 0);
    assert_eq!(tex.format(), penumbra_gpu::FORMAT);
    let s = rig.cooker.status(rig.id("/n")).unwrap();
    let warning = s.warning.unwrap_or_default();
    assert!(warning.contains("cannot filter or render 32-bit floats, so the node writes 16f"), "{warning}");
    assert_eq!(gpu.errors().count, 0);
}

/// `bypass` hands in0 on as it is and runs no pass. In a loop through a `tex.feedback` that
/// holds the state where it stands, frame after frame, and the passes carry on from there once
/// it goes off. Unwired in0: the shader runs as usual.
#[test]
fn bypass_holds_a_loop_and_runs_no_pass() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_bypass");
    std::fs::write(dir.join("nudge.wgsl"), NUDGE).unwrap();
    std::fs::write(dir.join("count.wgsl"), COUNT).unwrap();
    let [one, n, _] = nudge("32f");
    let ops = [
        one,
        n,
        create("/loop", "tex.feedback", &[]),
        connect("/one", "/loop", 0),
        connect("/n", "/loop", 1),
        connect("/loop", "/n", 0),
    ];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let step = 6.0 / 8192.0;
    rig.cook_until_new("/n", 0);
    let red = |rig: &mut Rig| {
        rig.clock.advance(1);
        rig.cook("/n");
        gpu.read(&rig.tex("/n").unwrap()).unwrap().get(0, 0).unwrap()[0]
    };
    let running = red(&mut rig);
    assert_eq!(running, 1.0 + 2.0 * step, "two cooks of six passes");

    rig.edit(&[super::set("/n.bypass", Value::Bool(true))]);
    for _ in 0..5 {
        assert_eq!(red(&mut rig), running, "bypassed, the loop stands");
    }
    // No pass ran: the output is the very texture the loop hands in.
    let out = rig.tex("/n").unwrap();
    let held = rig.tex("/loop").unwrap();
    assert!(out.same(&held));

    rig.edit(&[super::set("/n.bypass", Value::Bool(false))]);
    assert_eq!(red(&mut rig), running + step, "on from where it stood");

    // Nothing to hand on: the shader runs.
    let ops = [count(Value::Int(3), None), super::set("/count.bypass", Value::Bool(true))];
    let Some(px) = run("iter_bypass_unwired", &ops, "/count") else { return };
    assert_eq!(px.get(0, 0).map(|p| p[0]), Some(3.0));
}

/// While bypassed, each output is the very result its input holds, and an output the shader
/// does not write stays the same result too. So a reader of either cooks only when that result
/// changes: a paused simulation costs its readers nothing.
#[test]
fn a_bypassed_shader_does_not_recook_its_readers() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_bypass_readers");
    std::fs::write(dir.join("nudge.wgsl"), NUDGE).unwrap();
    let [one, n, _] = nudge("32f");
    let reader = |path: &str, output: u32| {
        [
            create(path, "tex.level", &[]),
            Op::Connect { from: "/n".parse().unwrap(), output, to: path.parse().unwrap(), input: 0 },
        ]
    };
    let [a, to_a] = reader("/a", 0);
    // Output 1: nudge writes out0 only, so out1 is the transparent stand-in.
    let [b, to_b] = reader("/b", 1);
    let ops = [
        one,
        n,
        create("/loop", "tex.feedback", &[]),
        connect("/one", "/loop", 0),
        connect("/n", "/loop", 1),
        connect("/loop", "/n", 0),
        a,
        to_a,
        b,
        to_b,
    ];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    rig.cook_until_new("/a", 0);
    rig.cook_until_new("/b", 0);
    let ids = [rig.id("/a"), rig.id("/b")];
    let frame = |rig: &mut Rig| {
        rig.clock.advance(1);
        rig.cooker.cook(&rig.net, rig.clock.now(), &ids, &[]);
    };
    let cooks = |rig: &Rig, path: &str| rig.cooker.status(rig.id(path)).unwrap().stats.cooks;
    let made = |rig: &Rig| gpu.read(&rig.tex("/n").unwrap()).unwrap().get(0, 0).unwrap()[0];

    // Running: the loop moves every frame, so /a recooks; /b reads the stand-in, which holds.
    frame(&mut rig);
    let (a0, b0) = (cooks(&rig, "/a"), cooks(&rig, "/b"));
    let before = made(&rig);
    for _ in 0..3 {
        frame(&mut rig);
    }
    assert!(made(&rig) > before, "the loop runs");
    assert_eq!(cooks(&rig, "/a"), a0 + 3, "a reader of a moving loop cooks every frame");
    assert_eq!(cooks(&rig, "/b"), b0, "the stand-in for an unwritten output stays the same result");

    // Bypassed: one frame to take the loop's texture, then nothing changes downstream.
    rig.edit(&[super::set("/n.bypass", Value::Bool(true))]);
    frame(&mut rig);
    let (a1, b1) = (cooks(&rig, "/a"), cooks(&rig, "/b"));
    let held = made(&rig);
    for _ in 0..5 {
        frame(&mut rig);
    }
    assert_eq!(made(&rig), held, "bypassed, the loop stands");
    assert_eq!(cooks(&rig, "/a"), a1, "a reader of a bypassed loop does not recook");
    assert_eq!(cooks(&rig, "/b"), b1, "nor does a reader of an output passed through");

    // On again: the readers follow the loop.
    rig.edit(&[super::set("/n.bypass", Value::Bool(false))]);
    frame(&mut rig);
    frame(&mut rig);
    assert!(made(&rig) > held, "on from where it stood");
    assert!(cooks(&rig, "/a") > a1, "a reader follows the running loop again");
}

/// Cooks `/n` until its status satisfies `done`, with the clock moving; the last status.
fn cook_until(
    rig: &mut Rig,
    done: impl Fn(&penumbra_graph::NodeStatus) -> bool,
) -> penumbra_graph::NodeStatus {
    let id = rig.id("/n");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        rig.clock.advance(1);
        rig.cook("/n");
        let s = rig.cooker.status(id).unwrap();
        if done(&s) || std::time::Instant::now() > deadline {
            return s;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
}

/// A bypassed shader that does not compile says so: an error while no version ever compiled,
/// so the component around it is marked; a warning while the last good version is kept.
#[test]
fn a_bypassed_shader_that_does_not_compile_says_so() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_bypass_broken");
    let broken = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return oops; }";
    std::fs::write(dir.join("nudge.wgsl"), broken).unwrap();
    let [one, n, wire] = nudge("16f");
    let mut rig =
        Rig::new(gpu.clone(), Some(&dir), &[one, n, wire, super::set("/n.bypass", Value::Bool(true))]);
    let s = cook_until(&mut rig, |s| s.error.is_some());
    assert!(s.error.as_deref().is_some_and(|e| e.contains("oops")), "{s:?}");

    // Compiled once, then broken: the picture still comes through, with a warning.
    std::fs::write(dir.join("nudge.wgsl"), NUDGE).unwrap();
    let s = cook_until(&mut rig, |s| s.error.is_none() && s.has_output);
    assert_eq!((s.error.clone(), s.warning.clone()), (None, None), "{s:?}");
    rig.edit(&[super::set("/n.bypass", Value::Bool(false))]);
    cook_until(&mut rig, |s| s.params.is_some());
    rig.edit(&[super::set("/n.bypass", Value::Bool(true))]);
    std::fs::write(dir.join("nudge.wgsl"), broken).unwrap();
    let s = cook_until(&mut rig, |s| s.warning.is_some());
    assert!(s.warning.as_deref().is_some_and(|w| w.contains("oops")), "{s:?}");
    assert!(rig.tex("/n").unwrap().same(&rig.tex("/one").unwrap()), "in0 is handed on");
}

/// A shader that declares `bypass` itself gets the error that names the clash, whatever the
/// node's own `bypass` holds.
#[test]
fn a_shader_param_named_bypass_is_refused_whatever_bypass_holds() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_bypass_reserved");
    let clash = "// @param bypass float = 0.5
@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(params.bypass); }";
    std::fs::write(dir.join("nudge.wgsl"), clash).unwrap();
    for held in [Value::Bool(true), Value::Bool(false)] {
        let [one, n, wire] = nudge("16f");
        let mut rig =
            Rig::new(gpu.clone(), Some(&dir), &[one, n, wire, super::set("/n.bypass", held.clone())]);
        let s = cook_until(&mut rig, |s| s.error.is_some());
        let e = s.error.unwrap_or_default();
        assert!(e.contains("`bypass` is a param of the node itself"), "{held:?}: {e}");
    }
}

/// A loop through a `tex.feedback` with `repeat` 3 runs its shader three times per frame: the
/// same bits as three frames of the loop without it. The passes count on over the runs, and
/// `bypass` holds the loop in every run.
#[test]
fn a_repeated_loop_equals_frames_and_counts_its_passes_over_the_runs() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("iter_repeat");
    std::fs::write(dir.join("nudge.wgsl"), NUDGE).unwrap();
    std::fs::write(dir.join("count.wgsl"), COUNT).unwrap();
    let ring = |repeat: i64| {
        let [one, n, _] = nudge("32f");
        let mut ops = vec![
            one,
            n,
            create("/loop", "tex.feedback", &[]),
            connect("/one", "/loop", 0),
            connect("/n", "/loop", 1),
            connect("/loop", "/n", 0),
        ];
        if repeat != 1 {
            ops.push(super::set("/loop.repeat", Value::Int(repeat)));
        }
        ops
    };
    let red = |rig: &mut Rig| {
        rig.cook("/n");
        let r = gpu.read(&rig.tex("/n").unwrap()).unwrap().get(0, 0).unwrap()[0];
        rig.clock.advance(1);
        r
    };
    let mut plain = Rig::new(gpu.clone(), Some(&dir), &ring(1));
    plain.cook_until_new("/n", 0);
    let mut by_frame = vec![gpu.read(&plain.tex("/n").unwrap()).unwrap().get(0, 0).unwrap()[0]];
    plain.clock.advance(1);
    for _ in 0..8 {
        by_frame.push(red(&mut plain));
    }
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ring(3));
    rig.cook_until_new("/n", 0);
    let first = gpu.read(&rig.tex("/n").unwrap()).unwrap().get(0, 0).unwrap()[0];
    rig.clock.advance(1);
    // The first frame may cook before the shader compiled; from the frame after, three runs.
    let start = by_frame.iter().position(|r| *r == first).expect("a value of the plain loop");
    assert_eq!(red(&mut rig), by_frame[start + 3]);
    assert_eq!(red(&mut rig), by_frame[start + 6]);
    let running = by_frame[start + 6];
    rig.edit(&[super::set("/n.bypass", Value::Bool(true))]);
    for _ in 0..3 {
        assert_eq!(red(&mut rig), running, "bypassed, the loop stands in every run");
    }

    // Two passes in each of three runs: pass numbers 0 to 5 of 6, red counts six passes.
    let ops = [
        create("/zero", "tex.constant", &[("width", Value::Int(2)), ("height", Value::Int(2))]),
        count(Value::Int(2), None),
        create("/loop", "tex.feedback", &[("repeat", Value::Int(3))]),
        connect("/zero", "/loop", 0),
        connect("/count", "/loop", 1),
        connect("/loop", "/count", 0),
    ];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let before = gpu.read(&rig.cook_until_new("/count", 0)).unwrap().get(0, 0).unwrap()[0];
    rig.clock.advance(1);
    rig.cook("/count");
    let px = gpu.read(&rig.tex("/count").unwrap()).unwrap();
    let [r, iteration, iterations, _] = px.get(0, 0).unwrap();
    assert_eq!((iteration, iterations), (5.0, 6.0));
    assert_eq!(r - before, 6.0, "one frame is six passes");
}
