//! The mip chains renderers share, on WARP: whatever writes a texture shows in the very next render,
//! and a picture that stands still is halved once.

use std::sync::Arc;

use super::relief_tests::{SIDE, centre, front_view, item, look, plane};
use super::*;
use crate::geo::IDENTITY;
use crate::video::{Converter, Planes, Transfer, VideoColor, VideoPlanes};
use crate::{AdapterChoice, Canvas, Pass, PassInput, Pixels, TexRing};

/// The side of the pictures here: a chain of seven levels.
const SIZE: u32 = 64;

/// A device of its own: the chains and their count are the device's.
fn own() -> Option<Gpu> {
    Gpu::headless(AdapterChoice::Software).ok()
}

fn made(gpu: &Gpu) -> u64 {
    gpu.inner.chains.made()
}

fn picture(tex: &Tex) -> Material {
    Material { texture: Some(tex.clone()), ..Material::constant() }
}

/// A plane showing `material`, half as large as its picture, so the level after the first shows.
fn show(gpu: &Gpu, renderer: &mut Renderer, model: &Arc<Model>, material: Material) -> Tex {
    let out = Tex::new(gpu, SIDE, SIDE, "colour").unwrap();
    let geo = Geo { items: vec![item(model, IDENTITY, material)], ..Geo::default() };
    renderer.render(gpu, &geo, &[], &front_view(), &look(), None, &out, None).unwrap();
    out
}

fn red(px: &Pixels) -> f32 {
    centre(px)[0]
}

fn halves(v: f32) -> Vec<u8> {
    let px = [v, v, v, 1.0].map(|c| half::f16::from_f32(c).to_le_bytes());
    px.concat().repeat((SIZE * SIZE) as usize)
}

fn uploaded(gpu: &Gpu, v: f32) -> Tex {
    gpu.upload_rgba16f(SIZE, SIZE, &mut halves(v), "picture").unwrap()
}

const FLAT: &str = "@fragment fn main() -> @location(0) vec4f { return vec4f(vec3f(params.v), 1.0); }";

fn flat(gpu: &Gpu, pass: &Pass, target: &Tex, v: f32) {
    let param = |_: &str| Some(penumbra_core::Value::Float(f64::from(v)));
    pass.render(gpu, target, &PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &param }).unwrap();
}

fn flat_pass(gpu: &Gpu) -> Pass {
    Pass::compile(gpu, "flat", FLAT, &[penumbra_core::ParamSpec::float("v", 0.0)]).unwrap()
}

/// A write of one brightness into a texture.
type Write<'a> = (&'static str, Box<dyn FnMut(&Tex, f32) + 'a>);

/// Every way a texture is written in this crate that takes a target of half floats, and two that go
/// around it.
fn writers(gpu: &Gpu) -> Vec<Write<'_>> {
    let params = [penumbra_core::ParamSpec::float("v", 0.0)];
    let pass = flat_pass(gpu);
    let storage = "@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u) {
        textureStore(out0, id.xy, vec4f(vec3f(params.v), 1.0));
    }";
    let shader = Pass::compile(gpu, "compute", storage, &params).unwrap();
    assert!(shader.is_compute());
    let program = "@compute @workgroup_size(8, 8, 1) fn fill(@builtin(global_invocation_id) id: vec3u) {
        textureStore(pic_out, id.xy, vec4f(vec3f(params.v), 1.0));
    }";
    let program = crate::Compute::compile(gpu, "fill", program, &params).unwrap();
    let full = [[0.0, 0.0], [SIZE as f32, 0.0], [SIZE as f32, SIZE as f32], [0.0, SIZE as f32]];
    let model = {
        let mut mesh = penumbra_mesh::prim::plane([4.0, 4.0]).unwrap();
        mesh.vertices.iter_mut().for_each(|v| v.uv = [0.5, 0.5]);
        Arc::new(Model::upload(gpu, mesh, "wide").unwrap().0)
    };
    let mut canvas = Canvas::new();
    let mut shapes = crate::Shapes::new();
    let mut scatter = crate::Scatter::new();
    let mut converter = Converter::new();
    let mut renderer = Renderer::new();
    let mut projection = crate::Projection::new(gpu);
    let whole = crate::projection::Look {
        region: [0.0, 0.0, 1.0, 1.0],
        peers: Vec::new(),
        blend: false,
        gamma: 1.0,
        pattern: false,
        test: None,
        overlay: None,
        tint: [1.0; 3],
        correction: None,
        flatten: 0.0,
        lift: 0.0,
        flat: None,
        stripes: None,
    };
    let linear = VideoColor { full_range: true, transfer: Transfer::Linear, kr_kb: (0.2126, 0.0722) };
    let raw = |tex: &Tex, v: f32| (halves(v), tex.size());
    let layout =
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(SIZE * 8), rows_per_image: Some(SIZE) };
    let mut kept: Option<(crate::tex::TexKey, wgpu::Texture)> = None;
    vec![
        ("pass", Box::new(move |t: &Tex, v| flat(gpu, &pass, t, v))),
        ("compute shader", Box::new(move |t: &Tex, v| flat(gpu, &shader, t, v))),
        (
            "compute program",
            Box::new(move |t: &Tex, v| {
                let param = move |_: &str| Some(penumbra_core::Value::Float(f64::from(v)));
                let input = crate::Dispatch {
                    volumes: &[],
                    pictures: &[],
                    data: None,
                    seconds: 0.0,
                    frame: 0,
                    param: &param,
                };
                program.run(gpu, "fill", crate::Out::Picture(t), &input).unwrap();
            }),
        ),
        ("upload", Box::new(|t: &Tex, v| gpu.write_rgba16f(t, &mut halves(v)).unwrap())),
        ("copy", Box::new(|t: &Tex, v| gpu.copy(&uploaded(gpu, v), t).unwrap())),
        (
            "copy of another format",
            Box::new(|t: &Tex, v| {
                let float = Tex::new_float(gpu, SIZE, SIZE, "float").unwrap();
                let pass = Pass::compile_in(
                    gpu,
                    "float",
                    FLAT,
                    &[penumbra_core::ParamSpec::float("v", 0.0)],
                    crate::FLOAT_FORMAT,
                );
                flat(gpu, &pass.unwrap(), &float, v);
                gpu.copy(&float, t).unwrap();
            }),
        ),
        (
            "canvas",
            Box::new(move |t: &Tex, v| {
                canvas.render(gpu, t, [v, v, v, 1.0], &[]).unwrap();
            }),
        ),
        (
            "shapes",
            Box::new(move |t: &Tex, v| {
                let color = [v, v, v, 1.0];
                let poly = crate::ShapePoly { points: &full, color, id: 0, motion: crate::STILL };
                shapes.render(gpu, t, &[poly], crate::ShapeMode::Outline { width: 500.0 }).unwrap();
            }),
        ),
        (
            "scatter",
            Box::new(move |t: &Tex, v| {
                let at = gpu.upload_rgba16f(1, 1, &mut halves(0.5)[..8].to_vec(), "at").unwrap();
                let settings = crate::ScatterSettings {
                    value: [v, v, v, 1.0],
                    splat: SIZE / 2,
                    units: crate::ScatterUnits::Share,
                    ..Default::default()
                };
                scatter.render(gpu, t, Some(&at), None, &settings).unwrap();
            }),
        ),
        (
            "stack",
            Box::new(|t: &Tex, v| {
                let mut stack = crate::Stack::new(gpu, 4, 4, 2, crate::stack::Precision::Half).unwrap();
                stack.push(gpu, &uploaded(gpu, v)).unwrap();
                let look = crate::stack::Look { reach: 0.0, offset: 0.0, blend: false };
                stack.read(gpu, None, t, look).unwrap();
            }),
        ),
        (
            "video",
            Box::new(move |t: &Tex, v| {
                let grey = (crate::readback::linear_to_srgb(v) * 255.0).round() as u8;
                let data = [grey, grey, grey, 255].repeat((SIZE * SIZE) as usize);
                let frame = VideoPlanes {
                    width: SIZE,
                    height: SIZE,
                    shift: (0, 0),
                    planes: Planes::Rgba8(&data),
                    color: linear,
                };
                converter.convert(gpu, &frame, t).unwrap();
            }),
        ),
        (
            "render",
            Box::new(move |t: &Tex, v| {
                let material = Material { color: [v, v, v, 1.0], ..Material::constant() };
                let geo = Geo { items: vec![item(&model, IDENTITY, material)], ..Geo::default() };
                renderer.render(gpu, &geo, &[], &front_view(), &look(), None, t, None).unwrap();
            }),
        ),
        (
            "projection",
            Box::new(move |t: &Tex, v| {
                let src = uploaded(gpu, v);
                let at = |x: f32, y: f32| crate::MeshVertex {
                    pos: [x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0],
                    uv: [x, y],
                };
                let item = crate::projection::Item {
                    key: 1,
                    tex: &src,
                    vertices: &[at(0.0, 0.0), at(1.0, 0.0), at(1.0, 1.0), at(0.0, 1.0)],
                    indices: &[0, 1, 2, 0, 2, 3],
                    viewport: [0.0, 0.0, SIZE as f32, SIZE as f32],
                    look: whole.clone(),
                    gain: None,
                    black: None,
                };
                projection.render(gpu, t, &[item]).unwrap();
            }),
        ),
        (
            "a texture handed out",
            Box::new(move |t: &Tex, v| {
                let (bytes, (width, height)) = raw(t, v);
                let extent = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
                gpu.queue().write_texture(t.texture().as_image_copy(), &bytes, layout, extent);
            }),
        ),
        (
            "a texture handed out long ago",
            Box::new(move |t: &Tex, v| {
                if !kept.as_ref().is_some_and(|(key, _)| key.is(t)) {
                    kept = Some((t.key(), t.texture().clone()));
                }
                let (bytes, (width, height)) = raw(t, v);
                let extent = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
                let texture = &kept.as_ref().unwrap().1;
                gpu.queue().write_texture(texture.as_image_copy(), &bytes, layout, extent);
            }),
        ),
    ]
}

#[test]
fn whatever_writes_a_texture_shows_in_the_next_render() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    for defer in [false, true] {
        for (name, mut write) in writers(&gpu) {
            let tex = Tex::new_storage(&gpu, SIZE, SIZE, name).unwrap();
            let (mut a, mut b) = (Renderer::new(), Renderer::new());
            let mut shown = Vec::new();
            {
                let _deferral = defer.then(|| gpu.defer());
                for v in [0.25f32, 0.75, 0.5, 0.5, 1.0] {
                    write(&tex, v);
                    for renderer in [&mut a, &mut b] {
                        shown.push((v, show(&gpu, renderer, &model, picture(&tex))));
                    }
                }
            }
            for (k, (v, out)) in shown.iter().enumerate() {
                let got = red(&gpu.read(out).unwrap());
                assert!((got - v).abs() < 0.01, "{name}, deferred {defer}, render {k}: {got}, not {v}");
            }
        }
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// The writers above that say so when they write leave the chain for the renders after.
#[test]
fn a_picture_that_stands_still_is_halved_once_for_all_renderers() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    for (name, mut write) in writers(&gpu) {
        let tex = Tex::new_storage(&gpu, SIZE, SIZE, name).unwrap();
        write(&tex, 0.25);
        let before = made(&gpu);
        let (mut a, mut b) = (Renderer::new(), Renderer::new());
        for _ in 0..3 {
            show(&gpu, &mut a, &model, picture(&tex));
            show(&gpu, &mut b, &model, picture(&tex));
        }
        let want = if name.contains("handed out") { 6 } else { 1 };
        assert_eq!(made(&gpu) - before, want, "{name}");
        write(&tex, 0.5);
        show(&gpu, &mut a, &model, picture(&tex));
        show(&gpu, &mut b, &model, picture(&tex));
        assert_eq!(made(&gpu) - before, want + if want == 1 { 1 } else { 2 }, "{name}, written again");
    }
    // Reading a picture is no write.
    let tex = uploaded(&gpu, 0.5);
    let mut r = Renderer::new();
    show(&gpu, &mut r, &model, picture(&tex));
    let before = made(&gpu);
    gpu.read(&tex).unwrap();
    gpu.read_async(&[&tex]).unwrap();
    gpu.copy(&tex, &Tex::new(&gpu, SIZE, SIZE, "copy").unwrap()).unwrap();
    show(&gpu, &mut r, &model, picture(&tex));
    assert_eq!(made(&gpu), before);
    // The values of its file are another chain than its light.
    let coded = tex.clone().decoded_from_srgb();
    let pbr = |t: &Tex| Material { shading: Shading::Pbr, roughness_map: Some(t.clone()), ..picture(t) };
    show(&gpu, &mut r, &model, pbr(&coded));
    show(&gpu, &mut r, &model, pbr(&coded));
    assert_eq!(made(&gpu), before + 1);
}

#[test]
fn a_ring_and_a_loop_show_every_step() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    let (pass, mut ring, mut renderer) = (flat_pass(&gpu), TexRing::new(), Renderer::new());
    let _deferral = gpu.defer();
    let mut shown = Vec::new();
    let mut last: Option<Tex> = None;
    for k in 0..9 {
        let tex = ring.next(&gpu, SIZE, SIZE, "ring").unwrap();
        flat(&gpu, &pass, &tex, k as f32 / 8.0);
        shown.push((k as f32 / 8.0, show(&gpu, &mut renderer, &model, picture(&tex))));
        last = Some(tex);
    }
    assert!(ring.len() < 4 && last.is_some(), "the textures went round");
    // A feedback loop: each step reads the step before and draws into the texture before that.
    let step = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
        return textureLoad(in0, vec2i(v.pos.xy), 0) + vec4f(0.125, 0.0, 0.0, 0.0);
    }";
    let step = Pass::compile(&gpu, "step", step, &[]).unwrap();
    let (mut from, mut to) = (uploaded(&gpu, 0.0), Tex::new(&gpu, SIZE, SIZE, "to").unwrap());
    for k in 1..8 {
        let input = PassInput { inputs: &[Some(&from)], seconds: 0.0, frame: 0, param: &|_| None };
        step.render(&gpu, &to, &input).unwrap();
        std::mem::swap(&mut from, &mut to);
        shown.push((k as f32 / 8.0, show(&gpu, &mut renderer, &model, picture(&from))));
    }
    for (v, out) in shown {
        assert!((red(&gpu.read(&out).unwrap()) - v).abs() < 1e-3, "{v}");
    }
}

#[test]
fn chains_go_with_their_pictures_and_when_nobody_asks_for_them() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    let mut renderer = Renderer::new();
    let one: u64 = (0..7).map(|l| u64::from((SIZE >> l) * (SIZE >> l)) * 8).sum();
    assert_eq!(gpu.render_chain_bytes(), 0);
    // A new texture in every frame: its chain is the one of the frame before.
    for k in 0..20 {
        let out = show(&gpu, &mut renderer, &model, picture(&uploaded(&gpu, k as f32 / 20.0)));
        assert!((red(&gpu.read(&out).unwrap()) - k as f32 / 20.0).abs() < 1e-3);
        assert_eq!(gpu.render_chain_bytes(), one, "frame {k}");
    }
    let kept: Vec<Tex> = (0..3).map(|_| uploaded(&gpu, 0.5)).collect();
    kept.iter().for_each(|t| drop(show(&gpu, &mut renderer, &model, picture(t))));
    assert_eq!(gpu.render_chain_bytes(), 3 * one, "the picture that is gone gave its chain");
    // Two renderers, one chain.
    show(&gpu, &mut Renderer::new(), &model, picture(&kept[0]));
    assert_eq!(gpu.render_chain_bytes(), 3 * one);
    for _ in 0..240 {
        show(&gpu, &mut renderer, &model, picture(&kept[0]));
        gpu.poll();
    }
    assert_eq!(gpu.render_chain_bytes(), one, "only the one in use stays");
    drop(kept);
    for _ in 0..61 {
        gpu.poll();
    }
    assert_eq!(gpu.render_chain_bytes(), 0);
}

#[test]
fn a_chain_that_could_not_be_filled_is_made_again() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    let mut renderer = Renderer::new();
    let tex = uploaded(&gpu, 0.75);
    let small = |r: &mut Renderer| {
        let out = Tex::new(&gpu, SIDE, SIDE, "colour").unwrap();
        let geo = Geo { items: vec![item(&model, IDENTITY, picture(&tex))], ..Geo::default() };
        r.render(&gpu, &geo, &[], &front_view(), &look(), None, &out, None).map(|()| out)
    };
    let pipelines = gpu.render_pipelines().unwrap();
    crate::testing::REFUSES.with(|f| f.set(true));
    let chain = gpu.inner.chains.of(&gpu, &pipelines.mips, [super::mips::Sampled::plain(tex.clone())]);
    crate::testing::REFUSES.with(|f| f.set(false));
    assert!(chain.is_err());
    assert!((red(&gpu.read(&small(&mut renderer).unwrap()).unwrap()) - 0.75).abs() < 1e-3);
}

/// An error outside every scope may be a lost submission: the chains are filled again.
#[test]
fn chains_are_made_again_after_an_error() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    let (mut renderer, tex) = (Renderer::new(), uploaded(&gpu, 0.5));
    let mut show = || {
        show(&gpu, &mut renderer, &model, picture(&tex));
    };
    show();
    gpu.poll();
    show();
    assert_eq!(made(&gpu), 1);
    // A buffer that cannot be: mapped for reading and writing at once.
    let _ = gpu.device().create_buffer(&wgpu::BufferDescriptor {
        label: Some("refused"),
        size: 4,
        usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::MAP_WRITE,
        mapped_at_creation: false,
    });
    assert_eq!(gpu.errors().count, 1);
    gpu.poll();
    show();
    assert_eq!(made(&gpu), 2);
    gpu.poll();
    show();
    assert_eq!(made(&gpu), 2);
}

/// A thread that writes pictures while another one draws them: once the writer has said what it
/// wrote, the next render shows it, however the two threads' waiting work is mixed.
#[test]
fn a_render_shows_what_another_thread_wrote() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    let pass = flat_pass(&gpu);
    let tex = Tex::new(&gpu, SIZE, SIZE, "shared").unwrap();
    flat(&gpu, &pass, &tex, 0.0);
    let (to_writer, orders) = std::sync::mpsc::channel::<f32>();
    let (done, written) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|s| {
        s.spawn(|| {
            let _deferral = gpu.defer();
            for v in orders {
                flat(&gpu, &pass, &tex, v);
                done.send(()).unwrap();
            }
        });
        let mut renderer = Renderer::new();
        // This thread's list is there first, so in order of the lists its work would go out first.
        let deferral = gpu.defer();
        for k in 1..=12 {
            let v = k as f32 / 16.0;
            to_writer.send(v).unwrap();
            written.recv().unwrap();
            let out = show(&gpu, &mut renderer, &model, picture(&tex));
            assert!((red(&gpu.read(&out).unwrap()) - v).abs() < 1e-3, "{v}");
        }
        drop(deferral);
        drop(to_writer);
    });
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}

/// More draws than a block of uniform memory holds, between passes and other renders that wait in the
/// same submission: each draw keeps its own numbers.
#[test]
fn a_render_of_many_draws_waits_with_the_others() {
    let Some(gpu) = own() else { return };
    let model = plane(&gpu, |uv| uv);
    let (columns, rows) = (30u32, 20u32);
    let wall = |shift: f32| {
        let items = (0..columns * rows).map(|k| {
            let (x, z) = (k % columns, k / columns);
            let (w, h) = (2.0 / f64::from(columns), 2.0 / f64::from(rows));
            let at = [(f64::from(x) + 0.5) * w - 1.0, 0.0, 1.0 - (f64::from(z) + 0.5) * h];
            let world =
                [[w, 0.0, 0.0, at[0]], [0.0, 1.0, 0.0, at[1]], [0.0, 0.0, h, at[2]], [0.0, 0.0, 0.0, 1.0]];
            let color = [k as f32 / 1024.0 + shift, 0.0, 0.0, 1.0];
            item(&model, world, Material { color, ..Material::constant() })
        });
        Geo { items: items.collect(), ..Geo::default() }
    };
    let pass = flat_pass(&gpu);
    let mut renderer = Renderer::new();
    let mut out = Vec::new();
    {
        let _deferral = gpu.defer();
        for shift in [0.0f32, 0.25] {
            let tex = Tex::new(&gpu, columns * 4, rows * 4, "wall").unwrap();
            renderer.render(&gpu, &wall(shift), &[], &front_view(), &look(), None, &tex, None).unwrap();
            let small = Tex::new(&gpu, SIZE, SIZE, "flat").unwrap();
            flat(&gpu, &pass, &small, shift + 0.5);
            out.push((shift, tex, small));
        }
    }
    for (shift, tex, small) in out {
        let px = gpu.read(&tex).unwrap();
        for k in 0..columns * rows {
            let got = px.get(k % columns * 4 + 2, k / columns * 4 + 2).unwrap()[0];
            let want = k as f32 / 1024.0 + shift;
            assert!((got - want).abs() < 1e-3, "draw {k}: {got}, not {want}");
        }
        assert!((red(&gpu.read(&small).unwrap()) - shift - 0.5).abs() < 1e-3);
    }
    assert_eq!(gpu.errors().count, 0, "{:?}", gpu.errors().last);
}
