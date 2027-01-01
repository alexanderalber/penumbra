//! `format` on the built-in pass nodes and on `tex.shader`, on WARP: each of 8, 16f and 32f is
//! the texture format written, 8 clips to 0 to 1, a change re-renders, a node without the param
//! writes 16f, a fold keeps 16f between its layers when it writes 8, and 32f falls back to 16f
//! with a warning where the GPU cannot render it. The kinds with their own passes or loaders
//! (blur, erode, dilate, ramp, text, layer, cache) write the asked format too, and a cache keeps
//! its frames in it, also frames a state file gives back as half floats.

use std::time::{Duration, Instant};

use penumbra_core::Value;
use penumbra_gpu::{BYTE_FORMAT, FLOAT_FORMAT, FORMAT, Gpu, Tex, TextureFormat};
use penumbra_graph::{Data, DataKind, Kept, Op, StateItem};

use super::{Rig, connect, create, gpu, scratch, set};

/// How far an 8-bit value may lie from the linear one written: a whole step of the sRGB
/// encoding, about 0.0076 at linear 0.75. Adapters round to the steps differently (WARP to the
/// nearest, llvmpipe at times to the one below), so half a step is not enough.
const BYTE_STEP: f32 = 0.008;

/// A 4 x 2 `tex.constant` of `rgb` (alpha 1), `format` set when given.
fn constant(path: &str, rgb: [f64; 3], format: Option<&str>) -> Op {
    let mut params = vec![
        ("color", Value::Vec4([rgb[0], rgb[1], rgb[2], 1.0])),
        ("width", Value::Int(4)),
        ("height", Value::Int(2)),
    ];
    if let Some(f) = format {
        params.push(("format", f.into()));
    }
    create(path, "tex.constant", &params)
}

/// Cooks `path` until its output is of `format`; a format other than 16f compiles in a job.
fn cook_until_format(rig: &mut Rig, path: &str, format: TextureFormat) -> Tex {
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut after = 0;
    loop {
        let t = rig.cook_until_new(path, after);
        if t.format() == format {
            return t;
        }
        after = rig.version(path);
        assert!(Instant::now() < deadline, "{path} never wrote {format:?}, still {:?}", t.format());
    }
}

fn first_pixel(gpu: &Gpu, tex: &Tex) -> [f32; 4] {
    gpu.read(tex).unwrap().get(0, 0).unwrap()
}

fn close(a: [f32; 4], b: [f32; 4], tolerance: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() <= tolerance)
}

fn no_warning(rig: &Rig, path: &str) {
    let s = rig.cooker.status(rig.id(path)).unwrap();
    assert!(s.warning.is_none() && s.error.is_none(), "{path}: {s:?}");
}

#[test]
fn each_format_is_written_and_8_clips_to_0_to_1() {
    let Some(gpu) = gpu() else { return };
    let rgb = [2.0, 0.5, -0.25];
    for (name, format, want, tolerance) in [
        ("16f", FORMAT, [2.0, 0.5, -0.25, 1.0], 0.0),
        ("32f", FLOAT_FORMAT, [2.0, 0.5, -0.25, 1.0], 0.0),
        // sRGB-encoded 8 bits: 0.5 comes back within a step of the curve there.
        ("8", BYTE_FORMAT, [1.0, 0.5, 0.0, 1.0], BYTE_STEP),
    ] {
        let mut rig = Rig::new(gpu.clone(), None, &[constant("/c", rgb, Some(name))]);
        let tex = cook_until_format(&mut rig, "/c", format);
        assert_eq!(tex.size(), (4, 2));
        let px = first_pixel(&gpu, &tex);
        assert!(close(px, want, tolerance), "{name}: {px:?}");
        no_warning(&rig, "/c");
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
}

#[test]
fn a_node_without_the_param_writes_16f_and_a_change_renders_again() {
    let Some(gpu) = gpu() else { return };
    // As in a project saved before the param existed: no `format` on either node.
    let ops = [
        constant("/c", [0.25, 1.5, 0.75], None),
        create("/l", "tex.level", &[("brightness", Value::Float(2.0))]),
        connect("/c", "/l", 0),
    ];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    let tex = rig.cook_until_new("/l", 0);
    assert_eq!(tex.format(), FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [0.5, 3.0, 1.5, 1.0]);

    rig.edit(&[set("/l.format", "8".into())]);
    let tex = cook_until_format(&mut rig, "/l", BYTE_FORMAT);
    assert!(close(first_pixel(&gpu, &tex), [0.5, 1.0, 1.0, 1.0], BYTE_STEP));
    no_warning(&rig, "/l");

    // Back to 16f: at once, from the pass every tex.level shares.
    let before = rig.version("/l");
    rig.edit(&[set("/l.format", "16f".into())]);
    let tex = rig.cook_until_new("/l", before);
    assert_eq!(tex.format(), FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [0.5, 3.0, 1.5, 1.0]);

    // And 8 again: compiled before, so it comes from the GPU's cache.
    rig.edit(&[set("/l.format", "8".into())]);
    let tex = cook_until_format(&mut rig, "/l", BYTE_FORMAT);
    assert_eq!(tex.bytes(), 4 * 4 * 2);
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
}

#[test]
fn a_composite_in_8_keeps_16f_between_its_layers() {
    let Some(gpu) = gpu() else { return };
    let ops = [
        constant("/a", [0.6, 0.0, 0.0], None),
        constant("/b", [0.6, 0.0, 0.0], None),
        constant("/c", [-0.5, 0.0, 0.0], None),
        create("/comp", "tex.composite", &[("op", "add".into()), ("format", "8".into())]),
        connect("/a", "/comp", 0),
        connect("/b", "/comp", 1),
        connect("/c", "/comp", 2),
    ];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    let tex = cook_until_format(&mut rig, "/comp", BYTE_FORMAT);
    // 0.6 + 0.6 - 0.5. Clipped to 1 after the first step, it would be 0.5.
    let red = first_pixel(&gpu, &tex)[0];
    assert!((red - 0.7).abs() < BYTE_STEP, "{red}");
}

#[test]
fn a_shader_in_8_clips_to_0_to_1() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("format_shader_8");
    std::fs::write(
        dir.join("bright.wgsl"),
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(2.0, 0.5, -1.0, 1.0); }",
    )
    .unwrap();
    let ops = [create(
        "/s",
        "tex.shader",
        &[
            ("file", "bright.wgsl".into()),
            ("resolution", "custom".into()),
            ("width", Value::Int(4)),
            ("height", Value::Int(2)),
            ("format", "8".into()),
        ],
    )];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let tex = cook_until_format(&mut rig, "/s", BYTE_FORMAT);
    assert!(close(first_pixel(&gpu, &tex), [1.0, 0.5, 0.0, 1.0], BYTE_STEP));
    no_warning(&rig, "/s");
}

#[test]
fn a_builtin_in_32f_falls_back_to_16f_with_a_warning_without_float_filtering() {
    let Ok(gpu) = Gpu::headless_without_float_filtering(penumbra_gpu::AdapterChoice::Software) else {
        return;
    };
    let mut rig = Rig::new(gpu.clone(), None, &[constant("/c", [2.0, 0.5, 0.25], Some("32f"))]);
    let tex = rig.cook_until_new("/c", 0);
    assert_eq!(tex.format(), FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [2.0, 0.5, 0.25, 1.0]);
    let warning = rig.cooker.status(rig.id("/c")).unwrap().warning.unwrap_or_default();
    assert!(warning.contains("cannot filter or render 32-bit floats, so the node writes 16f"), "{warning}");
    assert_eq!(gpu.errors().count, 0);
}

#[test]
fn kinds_with_their_own_passes_write_the_asked_format() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("format_kinds");
    let layers = dir.join("layers");
    std::fs::create_dir_all(&layers).unwrap();
    let data: Vec<u8> = (0..8).flat_map(|_| [255u8, 128, 0, 255]).collect();
    let img =
        craft_image_codecs::Image::from_u8(4, 2, craft_image_codecs::ChannelLayout::Rgba, data).unwrap();
    let png = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    std::fs::write(layers.join("01_only.png"), png).unwrap();
    let size = [("width", Value::Int(4)), ("height", Value::Int(2))];
    // (kind, params, whether in0 is the constant)
    type Case<'a> = (&'a str, Vec<(&'a str, Value)>, bool);
    let kinds: [Case; 8] = [
        ("tex.blur", vec![("size", Value::Float(2.0))], true),
        ("tex.blur", vec![("size", Value::Float(2.0)), ("direction", "vertical".into())], true),
        ("tex.erode", vec![], true),
        ("tex.dilate", vec![("size", Value::Vec2([0.0, 1.0]))], true),
        ("tex.dilate", vec![("size", Value::Vec2([9.0, 9.0])), ("shape", "round".into())], true),
        ("tex.ramp", size.to_vec(), false),
        ("tex.text", size.to_vec(), false),
        ("tex.layer", vec![("file", "layers".into())], false),
    ];
    for (name, format) in [("8", BYTE_FORMAT), ("32f", FLOAT_FORMAT), ("16f", FORMAT)] {
        for (kind, params, wired) in &kinds {
            let mut params = params.clone();
            params.push(("format", name.into()));
            let mut ops = vec![constant("/c", [0.5, 0.25, 0.75], None), create("/n", kind, &params)];
            if *wired {
                ops.push(connect("/c", "/n", 0));
            }
            let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
            let tex = cook_until_format(&mut rig, "/n", format);
            no_warning(&rig, "/n");
            let pixel = u64::from(format.block_copy_size(None).unwrap());
            assert_eq!(tex.bytes(), u64::from(tex.width() * tex.height()) * pixel);
            if *wired {
                // A flat picture stays as it is through every pass, also in 8 bits.
                let px = first_pixel(&gpu, &tex);
                assert!(close(px, [0.5, 0.25, 0.75, 1.0], BYTE_STEP), "{kind} in {name}: {px:?}");
            }
        }
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
}

#[test]
fn a_blur_in_8_keeps_16f_between_its_passes() {
    let Some(gpu) = gpu() else { return };
    let dir = scratch("format_blur_8");
    // One very bright pixel in the middle of 5 x 5 black.
    std::fs::write(
        dir.join("dot.wgsl"),
        "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            let p = vec2i(v.pos.xy);
            return select(vec4f(0.0, 0.0, 0.0, 1.0), vec4f(40.0, 0.0, 0.0, 1.0), p.x == 2 && p.y == 2);
        }",
    )
    .unwrap();
    let ops = [
        create(
            "/dot",
            "tex.shader",
            &[
                ("file", "dot.wgsl".into()),
                ("resolution", "custom".into()),
                ("width", Value::Int(5)),
                ("height", Value::Int(5)),
            ],
        ),
        create("/blur", "tex.blur", &[("size", Value::Float(3.0)), ("format", "8".into())]),
        connect("/dot", "/blur", 0),
    ];
    let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
    let tex = cook_until_format(&mut rig, "/blur", BYTE_FORMAT);
    // Across, the centre keeps about 0.4 of 40; down, 0.4 of that: far above 1, so white.
    // Clipped to 1 after the first pass, the centre would be about 0.4.
    let red = gpu.read(&tex).unwrap().get(2, 2).unwrap()[0];
    assert!(red > 0.99, "{red}");
}

/// The frames `path` keeps and their bytes, as the memory panel counts them.
/// A compile for a pass that the node stopped using does not count: the node is done with what it
/// shows, and a command that waits for it goes on at once.
#[test]
fn a_compile_nobody_needs_any_more_is_not_waited_for() {
    use penumbra_graph::JobStatus;
    let Some(gpu) = gpu() else { return };
    let dir = scratch("format_left");
    std::fs::write(dir.join("look.cube"), "LUT_1D_SIZE 2\n0 0 0\n1 1 1\n").unwrap();
    let busy = |rig: &Rig| {
        let s = rig.cooker.status(rig.id("/n")).unwrap();
        matches!(s.job, Some(JobStatus::Queued | JobStatus::Running { .. }))
    };
    let choose = |name: &str, v: &str| set(&format!("/n.{name}"), v.into());
    let smooth = |v: f64| set("/n.smooth", Value::Float(v));
    let map = connect("/map", "/n", 1);
    let unmap = Op::Disconnect { to: "/n".parse().unwrap(), input: 1 };
    // What starts the compile, and what then does without its pass.
    let cases: [(&str, Vec<Op>, Vec<Op>); 7] = [
        ("tex.dilate", vec![choose("format", "8")], vec![choose("shape", "round"), choose("format", "16f")]),
        (
            "tex.erode",
            vec![choose("shape", "round"), choose("format", "8")],
            vec![choose("shape", "box"), choose("format", "16f")],
        ),
        ("tex.blur", vec![choose("format", "8")], vec![map.clone(), choose("format", "16f")]),
        ("tex.blur", vec![map, choose("format", "8")], vec![unmap, choose("format", "16f")]),
        ("tex.bloom", vec![smooth(1.0)], vec![smooth(0.0)]),
        ("tex.lookup", vec![choose("file", "look.cube"), choose("format", "8")], vec![choose("file", "")]),
        (
            "tex.lookup",
            vec![choose("file", "look.cube"), choose("format", "8")],
            vec![choose("file", ""), choose("format", "16f"), choose("file", "none.cube")],
        ),
    ];
    for (i, (kind, start, leave)) in cases.into_iter().enumerate() {
        let grey = [0.5; 3];
        let ops = [
            constant("/src", grey, None),
            constant("/map", grey, None),
            create("/n", kind, &[]),
            connect("/src", "/n", 0),
        ];
        let mut rig = Rig::new(gpu.clone(), Some(&dir), &ops);
        rig.cook("/n");
        rig.edit(&start);
        // Until the compile runs: a file has to load first, and a smooth glow needs a frame before.
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            rig.clock.advance(1);
            rig.cook("/n");
            let has_pass = kind != "tex.lookup" || rig.tex("/n").is_some() && i > 0;
            if has_pass && busy(&rig) {
                break;
            }
            assert!(Instant::now() < deadline, "{i} {kind}: no compile started");
        }
        for op in leave {
            rig.edit(&[op]);
            rig.cook("/n");
        }
        // A file that is still wanted gets its time.
        let deadline = Instant::now() + Duration::from_secs(3);
        while busy(&rig) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
            rig.cook("/n");
        }
        assert!(!busy(&rig), "{i} {kind}: still waits for the pass it left");
    }
}

fn cache_bytes(rig: &Rig, path: &str) -> u64 {
    rig.cooker.gpu_bytes(rig.id(path)).unwrap()
}

#[test]
fn a_cache_in_8_keeps_8_bit_frames_in_half_the_memory() {
    let Some(gpu) = gpu() else { return };
    let ops = |format: &str| {
        [
            constant("/c", [0.5, 0.25, 0.75], None),
            create("/cache", "tex.cache", &[("length", Value::Int(3)), ("format", format.into())]),
            connect("/c", "/cache", 0),
        ]
    };
    let mut bytes = Vec::new();
    for (name, format) in [("16f", FORMAT), ("8", BYTE_FORMAT)] {
        let mut rig = Rig::new(gpu.clone(), None, &ops(name));
        for _ in 0..3 {
            rig.clock.advance(1);
            rig.cook("/cache");
        }
        let tex = rig.tex("/cache").unwrap();
        assert_eq!(tex.format(), format, "{name}");
        assert!(close(first_pixel(&gpu, &tex), [0.5, 0.25, 0.75, 1.0], BYTE_STEP), "{name}");
        no_warning(&rig, "/cache");
        bytes.push(cache_bytes(&rig, "/cache"));
    }
    assert_eq!(bytes, [3 * 4 * 2 * 8, 3 * 4 * 2 * 4]);
}

#[test]
fn a_cache_brings_frames_of_another_format_into_its_own() {
    let Some(gpu) = gpu() else { return };
    // A 32f input into a cache left at 16f: the frames are half floats.
    let mut rig = Rig::new(
        gpu.clone(),
        None,
        &[
            constant("/c", [0.5, 0.25, 0.75], Some("32f")),
            create("/cache", "tex.cache", &[("length", Value::Int(2))]),
            connect("/c", "/cache", 0),
        ],
    );
    let tex = cook_until_format(&mut rig, "/cache", FORMAT);
    assert_eq!(first_pixel(&gpu, &tex), [0.5, 0.25, 0.75, 1.0]);

    // A state file gives frames of 8 bits back as half floats; a held cache in 8 takes them
    // and keeps them as 8 bits, in order.
    let mut source = Rig::new(gpu.clone(), None, &[constant("/c", [0.2, 0.0, 0.0], None)]);
    let older = source.cook_until_new("/c", 0);
    source.edit(&[set("/c.color", Value::Vec4([0.6, 0.0, 0.0, 1.0]))]);
    let newer = source.cook_until_new("/c", source.version("/c"));
    assert_eq!((older.format(), newer.format()), (FORMAT, FORMAT));
    let ops = [create(
        "/cache",
        "tex.cache",
        &[("length", Value::Int(2)), ("record", Value::Bool(false)), ("format", "8".into())],
    )];
    let mut rig = Rig::new(gpu.clone(), None, &ops);
    rig.cooker.cook(&rig.net, rig.clock.now(), &[], &[]);
    let items = [newer, older].map(|t| StateItem::Data(Data::new(DataKind::Tex, t))).to_vec();
    rig.cooker.restore(rig.id("/cache"), Kept::State(items)).unwrap();
    let tex = cook_until_format(&mut rig, "/cache", BYTE_FORMAT);
    assert!((first_pixel(&gpu, &tex)[0] - 0.6).abs() < BYTE_STEP);
    assert_eq!(cache_bytes(&rig, "/cache"), 2 * 4 * 2 * 4);
    rig.edit(&[set("/cache.index", Value::Int(1))]);
    let tex = rig.cook_until_new("/cache", rig.version("/cache"));
    assert_eq!(tex.format(), BYTE_FORMAT);
    assert!((first_pixel(&gpu, &tex)[0] - 0.2).abs() < BYTE_STEP);
    // Held 8-bit frames are state again.
    let kept = rig.cooker.kept();
    let [(_, Kept::State(items))] = kept.as_slice() else { panic!("{kept:?}") };
    assert_eq!(items.len(), 2);
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors());
}
