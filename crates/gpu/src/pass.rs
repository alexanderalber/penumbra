//! Fullscreen fragment passes: the one way `tex` nodes render, built-in and shader node alike.
//!
//! A pass is WGSL source with a fragment entry point `main`, plus declared parameters. A source
//! whose `main` is a compute entry point instead is a compute pass (see the end of these docs).
//! The
//! source gets a prelude appended (WGSL declarations may come in any order, so line numbers in
//! error messages stay those of the source):
//!
//! ```wgsl
//! struct PnVertex { @builtin(position) pos: vec4f, @location(0) uv: vec2f }  // uv: 0..1, top left
//! var<uniform> pn: PnFrame;          // pn.resolution (pixels), pn.texel (1 / resolution),
//!                                    // pn.iteration (0 first), pn.iterations (passes this cook),
//!                                    // pn.grid (a compute pass's invocations along x and y,
//!                                    // the resolution for a fragment pass)
//! var<uniform> pn_time: PnTime;      // pn_time.seconds, pn_time.frame (show time, [`time_words`])
//! var<uniform> params: Params;       // one field per declared numeric parameter
//! var in0, in1, ..., in7: texture_2d<f32>;      // inputs, transparent black when unconnected
//! var pn_clamp, pn_repeat, pn_mirror: sampler;  // linear filtering, three edge modes
//! fn pn_pixel(t: texture_2d<f32>, v: PnVertex) -> vec4f // exact pixel, or resampled if resized
//! fn pn_noise(p: vec3f, seed: u32) -> f32       // gradient noise, about -1..1, integer hashes
//! fn pn_value_noise(p: vec3f, seed: u32) -> f32
//! fn pn_cycle(rate: f32) -> f32                 // 0..1, `rate` times per second, at any show time
//! struct PnDrift { cell: i32, part: f32 }
//! fn pn_drift(rate: f32) -> PnDrift             // show time * rate, whole and fraction
//! fn pn_noise_at(cell: vec3i, part: vec3f, seed: u32) -> f32        // pn_noise(cell + part)
//! fn pn_value_noise_at(cell: vec3i, part: vec3f, seed: u32) -> f32
//! fn pn_hash(p: vec3u) -> vec3u                 // PCG3D
//! fn pn_unpremultiply(c: vec4f) -> vec4f
//! fn pn_luma(rgb: vec3f) -> f32                 // Rec. 709 weights, linear light
//! fn pn_extend(t: texture_2d<f32>, uv: vec2f, mode: i32) -> vec4f
//!                                               // 0 hold, 1 zero, 2 repeat, 3 mirror outside 0..1
//! fn pn_area(t: texture_2d<f32>, s: sampler, uv: vec2f, footprint: vec2f) -> vec4f
//!                                               // mean over `footprint` source texels (downscaling)
//! fn pn_resample(t: texture_2d<f32>, uv: vec2f, footprint: vec2f, mode: i32, edge: i32) -> vec4f
//!                                               // scaling: 0 linear, 1 cubic, 2 nearest;
//!                                               // edge as in pn_extend (zero holds here)
//! struct PnPalette { count: i32, ... }           // a palette param's field; read it with these
//! fn pn_palette(p: PnPalette, i: i32) -> vec4f  // colour i, wrapping (also below 0)
//! fn pn_colormap(p: PnPalette, t: f32) -> vec4f // 0..1 along the colours, blended
//! fn pn_band(p: PnPalette, t: f32) -> vec4f     // 0..1 in equal bands, one per colour
//! ```
//!
//! Parameter fields: `bool` is `u32` (0 or 1), `int` and `choice` are `i32` (a choice also gets
//! a constant per entry, `const <param>_<entry>: i32`), `float` is `f32`, vectors are `vec2f` to
//! `vec4f`, a colour is a `vec4f` (straight alpha, linear), a palette a `PnPalette` (its
//! colours linear, straight alpha; `count` 0 for an empty one, whose colours are all zero).
//! Text and file parameters have no field. Whether the shader reads `pn_time` is detected, which is what makes a shader node
//! time-dependent or not.
//!
//! `main` returns one picture as `@location(0) vec4f`, or several as a struct whose members are
//! `@location(0)` to `@location(3)` ([`OUTPUTS`]); every target of a pass has the pass's format.
//!
//! A compute pass (`@compute @workgroup_size(...) fn main(@builtin(global_invocation_id) id:
//! vec3u)`) has the same prelude, plus its outputs as write-only storage textures in the
//! pass's format (half floats for an 8-bit pass, which are copied into the 8-bit targets
//! afterwards):
//!
//! ```wgsl
//! var out0, out1, out2, out3: texture_storage_2d<rgba16float, write>;  // the outputs
//! ```
//!
//! It writes them with `textureStore` anywhere; every output is cleared to transparent black
//! first. One invocation runs per output pixel, or as the header's `// @dispatch` says
//! ([`Dispatch`]); `pn.grid` holds that grid, so `main` returns early for ids beyond it.

use std::collections::hash_map::DefaultHasher;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex};

use penumbra_core::{Error, ParamKind, ParamSpec, Value, lock, palette};

use crate::header::Dispatch;
use crate::tex::{TexKey, Writing};
use crate::{BYTE_FORMAT, Deferral, Done, FLOAT_FORMAT, FORMAT, FORMATS, Gpu, Tex};

/// Texture inputs every pass has (`in0` to `in7`). 8 sampled textures per fragment stage, well
/// inside the 16 that WebGPU guarantees on every adapter (WARP included).
pub const INPUTS: usize = 8;

/// Most pictures one pass writes (`@location(0)` to `@location(3)` of `main`'s result). wgpu's
/// default limit of 32 bytes per pixel across all targets ([`Pass::compile_in`] checks it) fits
/// 4 targets at 8 bits or half floats and 2 at 32-bit floats.
pub const OUTPUTS: usize = 4;

/// The formats a compute pass writes as storage: an 8-bit pass writes [`FORMAT`] and copies.
pub const STORAGE_FORMATS: [wgpu::TextureFormat; 2] = [FORMAT, FLOAT_FORMAT];

/// The bind group of a compute pass's outputs (`out0` to `out3`).
const OUTPUT_GROUP: u32 = 2;

const PRELUDE: &str = r#"
// ---- penumbra prelude ----
struct PnFrame { resolution: vec2f, texel: vec2f, iteration: i32, iterations: i32, grid: vec2u }
struct PnTime { seconds: f32, frame: f32, rest: f32, _pn0: f32 }
struct PnVertex { @builtin(position) pos: vec4f, @location(0) uv: vec2f }
@group(0) @binding(0) var<uniform> pn: PnFrame;
@group(0) @binding(1) var<uniform> pn_time: PnTime;
@group(0) @binding(2) var<uniform> params: Params;
@group(1) @binding(0) var in0: texture_2d<f32>;
@group(1) @binding(1) var in1: texture_2d<f32>;
@group(1) @binding(2) var in2: texture_2d<f32>;
@group(1) @binding(3) var in3: texture_2d<f32>;
@group(1) @binding(4) var in4: texture_2d<f32>;
@group(1) @binding(5) var in5: texture_2d<f32>;
@group(1) @binding(6) var in6: texture_2d<f32>;
@group(1) @binding(7) var in7: texture_2d<f32>;
@group(1) @binding(8) var pn_clamp: sampler;
@group(1) @binding(9) var pn_repeat: sampler;
@group(1) @binding(10) var pn_mirror: sampler;

@vertex
fn pn_vs(@builtin(vertex_index) i: u32) -> PnVertex {
    // One triangle covering the target; uv (0, 0) is the top left corner.
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var v: PnVertex;
    v.pos = vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    v.uv = vec2f(x, y);
    return v;
}

// Pointwise operations must not blend neighbours through rounded texture coordinates.
fn pn_pixel(t: texture_2d<f32>, v: PnVertex) -> vec4f {
    if all(textureDimensions(t) == vec2u(pn.resolution)) {
        return textureLoad(t, vec2i(v.pos.xy), 0);
    }
    return textureSampleLevel(t, pn_clamp, v.uv, 0.0);
}
"#;

/// `pn_time` for a shader: the seconds, the frame, and what the seconds lost by becoming a 32-bit
/// float (`pn_time.rest`). After 3 days that float moves in steps of 31 ms, so `pn_drift` and
/// `pn_cycle` put the rest back.
///
/// A float holds whole numbers up to 2^24, 77.7 hours at 60 frames per second. From there on the
/// frame starts again at 2^23, every 38.8 hours: every frame keeps a number of its own, odd and
/// even still alternate, and a shader that sets itself up at frame 0 does not start over.
pub(crate) fn time_words(seconds: f64, frame: i64) -> [f32; 4] {
    const HALF: i64 = 1 << 23;
    let seconds = if seconds.is_finite() { seconds } else { 0.0 };
    let near = seconds as f32;
    let frame = if frame < 2 * HALF { frame } else { HALF + frame % HALF };
    [near, frame as f32, (seconds - f64::from(near)) as f32, 0.0]
}

/// The hashes and noise every shader gets, and the motion that stays smooth in a long show:
/// fragment passes, material programs and compute programs alike.
pub(crate) const SHARED: &str = r#"
// PCG3D (Jarzynski and Olano 2020). Integer hashes are bit-identical on every backend, unlike
// fract(sin(x) * 43758), which differs by up to 254 LSB between Vulkan and DX12.
fn pn_hash(p: vec3u) -> vec3u {
    var v = p * 1664525u + 1013904223u;
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3u(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return v;
}

fn pn_cell(c: vec3i, seed: u32) -> vec3f {
    let s = pn_hash(vec3u(seed, seed ^ 0x5bd1e995u, ~seed));
    // 24 bits per component, exactly representable: -1..1.
    return vec3f(pn_hash(bitcast<vec3u>(c) ^ s) >> vec3u(8u)) * (2.0 / 16777215.0) - 1.0;
}

fn pn_fade(t: vec3f) -> vec3f {
    return t * t * t * (t * (t * 6.0 - 15.0) + 10.0);
}

fn pn_noise(p: vec3f, seed: u32) -> f32 {
    return pn_noise_at(vec3i(floor(p)), p - floor(p), seed);
}

// pn_noise at `i + f`, `f` in 0..1, for a place too far out for one float.
fn pn_noise_at(i: vec3i, f: vec3f, seed: u32) -> f32 {
    let u = pn_fade(f);
    var n: array<f32, 8>;
    for (var k = 0u; k < 8u; k++) {
        let o = vec3i(i32(k & 1u), i32((k >> 1u) & 1u), i32(k >> 2u));
        n[k] = dot(pn_cell(i + o, seed), f - vec3f(o));
    }
    let x0 = mix(mix(n[0], n[1], u.x), mix(n[2], n[3], u.x), u.y);
    let x1 = mix(mix(n[4], n[5], u.x), mix(n[6], n[7], u.x), u.y);
    return mix(x0, x1, u.z);
}

fn pn_value_noise(p: vec3f, seed: u32) -> f32 {
    return pn_value_noise_at(vec3i(floor(p)), p - floor(p), seed);
}

fn pn_value_noise_at(i: vec3i, f: vec3f, seed: u32) -> f32 {
    let u = pn_fade(f);
    var n: array<f32, 8>;
    for (var k = 0u; k < 8u; k++) {
        let o = vec3i(i32(k & 1u), i32((k >> 1u) & 1u), i32(k >> 2u));
        n[k] = pn_cell(i + o, seed).x;
    }
    let x0 = mix(mix(n[0], n[1], u.x), mix(n[2], n[3], u.x), u.y);
    let x1 = mix(mix(n[4], n[5], u.x), mix(n[6], n[7], u.x), u.y);
    return mix(x0, x1, u.z);
}

// Show time times `rate`: the whole number in `cell`, the fraction in `part` (0..1). As one float
// the product moves in steps of 1/32 beyond 262144.
struct PnDrift { cell: i32, part: f32 }

fn pn_drift(rate: f32) -> PnDrift {
    let whole = floor(pn_time.seconds);
    // Whole seconds times the rate, exact: whole numbers and 32 bits of fraction.
    let size = abs(rate);
    let n = u32(abs(whole));
    let f = u32((size - floor(size)) * 4294967296.0);
    let low = (n & 0xffffu) * (f & 0xffffu);
    let a = (n & 0xffffu) * (f >> 16u);
    let b = (n >> 16u) * (f & 0xffffu);
    let carry = ((low >> 16u) + (a & 0xffffu) + (b & 0xffffu)) >> 16u;
    let high = (n >> 16u) * (f >> 16u) + (a >> 16u) + (b >> 16u) + carry;
    var cell = i32(n * u32(floor(size)) + high);
    var part = f32(n * f) / 4294967296.0;
    if ((rate < 0.0) != (whole < 0.0)) {
        cell = -cell;
        part = -part;
    }
    // And the share of the second that has begun.
    part += (pn_time.seconds - whole + pn_time.rest) * rate;
    return PnDrift(cell + i32(floor(part)), part - floor(part));
}

// Runs from 0 to 1 `rate` times per second.
fn pn_cycle(rate: f32) -> f32 {
    return pn_drift(rate).part;
}

fn pn_unpremultiply(c: vec4f) -> vec4f {
    if (c.a <= 0.0) {
        return vec4f(0.0);
    }
    return vec4f(c.rgb / c.a, c.a);
}

fn pn_luma(rgb: vec3f) -> f32 {
    return dot(rgb, vec3f(0.2126, 0.7152, 0.0722));
}
"#;

const PRELUDE_REST: &str = r#"
// The edge modes of the `extend` choices: hold, zero, repeat, mirror.
fn pn_extend(t: texture_2d<f32>, uv: vec2f, mode: i32) -> vec4f {
    switch mode {
        case 1: {
            if (any(uv < vec2f(0.0)) || any(uv > vec2f(1.0))) {
                return vec4f(0.0);
            }
            return textureSampleLevel(t, pn_clamp, uv, 0.0);
        }
        case 2: {
            return textureSampleLevel(t, pn_repeat, uv, 0.0);
        }
        case 3: {
            return textureSampleLevel(t, pn_mirror, uv, 0.0);
        }
        default: {
            return textureSampleLevel(t, pn_clamp, uv, 0.0);
        }
    }
}

// Mean of the source over `footprint` texels around `uv`, so shrinking does not alias. Each
// linear tap averages up to two texels per axis, so half as many taps as texels, at most 8 x 8.
fn pn_area(t: texture_2d<f32>, s: sampler, uv: vec2f, footprint: vec2f) -> vec4f {
    return pn_box(t, s, uv, footprint, 8.0);
}

// The source at `uv` for an output pixel `footprint` source texels wide. `mode` 0 linear
// (bilinear growing, the mean of the footprint shrinking), 1 cubic (Catmull-Rom, its kernel
// stretched over the footprint shrinking); both count every texel up to 512 texels per pixel
// (cubic 128) and skip some beyond. 2 nearest (the one texel under the pixel, hard edges, aliases when shrinking).
// `edge` is pn_extend's numbering (zero holds), applied per tap, so a caller inlines this once,
// not once per sampler: three copies made a shader WARP took longer to run than a read waits.
// Ifs, not a switch whose every case returns: FXC (Direct3D) rejects that as a path
// without a return.
fn pn_resample(t: texture_2d<f32>, uv: vec2f, footprint: vec2f, mode: i32, edge: i32) -> vec4f {
    let size = vec2f(textureDimensions(t));
    if (mode == 1) {
        let x = uv * size;
        let n = vec2i(pn_cubic_count(footprint.x), pn_cubic_count(footprint.y));
        // A tap stands for the texels up to the next: the mean of them.
        let span = vec2f(pn_cubic_step(footprint.x), pn_cubic_step(footprint.y));
        var sum = vec4f(0.0);
        var weight = 0.0;
        for (var j = 0; j < n.y; j++) {
            let ty = pn_cubic_tap(x.y, footprint.y, j);
            for (var i = 0; i < n.x; i++) {
                let tx = pn_cubic_tap(x.x, footprint.x, i);
                let w = tx.y * ty.y;
                sum += w * pn_box_edge(t, edge, vec2f(tx.x, ty.x) / size, span);
                weight += w;
            }
        }
        sum /= weight;
        // The kernel's negative lobes overshoot at hard edges: no negative light, alpha 0..1.
        return vec4f(max(sum.rgb, vec3f(0.0)), clamp(sum.a, 0.0, 1.0));
    }
    if (mode == 2) {
        // A texel's centre, where linear filtering returns that texel alone.
        return pn_tap(t, edge, (floor(uv * size) + 0.5) / size);
    }
    if (all(footprint <= vec2f(16.0))) {
        return pn_box_edge(t, edge, uv, footprint);
    }
    // Beyond 16 texels a row of boxes, each an even number of whole texels wide, so its taps sit
    // on texel edges and average exactly; the row is snapped to whole texels.
    let part = 2.0 * ceil(footprint / 32.0);
    let n = vec2i(clamp(round(footprint / part), vec2f(1.0), vec2f(32.0)));
    let start = round(uv * size - vec2f(n) * part * 0.5);
    var sum = vec4f(0.0);
    for (var j = 0; j < n.y; j++) {
        for (var i = 0; i < n.x; i++) {
            let at = start + (vec2f(f32(i), f32(j)) + 0.5) * part;
            sum += pn_box_edge(t, edge, at / size, part);
        }
    }
    return sum / f32(n.x * n.y);
}

fn pn_box(t: texture_2d<f32>, s: sampler, uv: vec2f, footprint: vec2f, most: f32) -> vec4f {
    let texel = 1.0 / vec2f(textureDimensions(t));
    let n = vec2i(clamp(ceil(footprint * 0.5), vec2f(1.0), vec2f(most)));
    var sum = vec4f(0.0);
    for (var j = 0; j < n.y; j++) {
        for (var i = 0; i < n.x; i++) {
            let o = (vec2f(f32(i), f32(j)) + 0.5) / vec2f(n) - 0.5;
            sum += textureSampleLevel(t, s, uv + o * footprint * texel, 0.0);
        }
    }
    return sum / f32(n.x * n.y);
}

// pn_box with up to 8 x 8 taps, through the sampler `edge` names.
fn pn_box_edge(t: texture_2d<f32>, edge: i32, uv: vec2f, footprint: vec2f) -> vec4f {
    let texel = 1.0 / vec2f(textureDimensions(t));
    let n = vec2i(clamp(ceil(footprint * 0.5), vec2f(1.0), vec2f(8.0)));
    var sum = vec4f(0.0);
    for (var j = 0; j < n.y; j++) {
        for (var i = 0; i < n.x; i++) {
            let o = (vec2f(f32(i), f32(j)) + 0.5) / vec2f(n) - 0.5;
            sum += pn_tap(t, edge, uv + o * footprint * texel);
        }
    }
    return sum / f32(n.x * n.y);
}

// One linear sample with `edge`'s edge mode: 2 repeat, 3 mirror, else held. One sampler and
// selects, no branch: branches in the nested loops of pn_resample blew the shader up. Mirrored
// or held, a point is moved inside the outer texels' centres, where the repeating sampler
// blends nothing from the other side, which is what a mirroring or clamping sampler returns.
fn pn_tap(t: texture_2d<f32>, edge: i32, uv: vec2f) -> vec4f {
    let half = 0.5 / vec2f(textureDimensions(t));
    let mirrored = 1.0 - abs(fract(uv * 0.5) * 2.0 - 1.0);
    let inside = clamp(select(uv, mirrored, edge == 3), half, 1.0 - half);
    return textureSampleLevel(t, pn_repeat, select(inside, uv, edge == 2), 0.0);
}

// Catmull-Rom weight at distance `x`, in kernel units; 0 from 2 on.
fn pn_catmull_rom(x: f32) -> f32 {
    let a = abs(x);
    if (a < 1.0) {
        return (1.5 * a - 2.5) * a * a + 1.0;
    }
    if (a < 2.0) {
        return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    }
    return 0.0;
}

// Catmull-Rom taps along one axis for an output pixel `k` source texels wide. The kernel is 4
// texels wide growing and stretched to 4k shrinking. Up to 8 texels per pixel a tap sits on
// every texel's centre. Beyond, taps sit on texel edges an even number of texels apart, each
// the mean of the texels up to the next (linear filtering averages the two at an edge
// equally): each texel counts once, up to 33 taps.
fn pn_cubic_count(k: f32) -> i32 {
    return i32(ceil(4.0 * max(k, 1.0) / pn_cubic_step(k))) + 1;
}

fn pn_cubic_step(k: f32) -> f32 {
    if (k <= 8.0) {
        return 1.0;
    }
    return 2.0 * ceil(k / 16.0);
}

// Tap `i` at `x` (texels from the edge): its position in texels and its weight, not yet
// normalised.
fn pn_cubic_tap(x: f32, k: f32, i: i32) -> vec2f {
    let unit = max(k, 1.0);
    let step = pn_cubic_step(k);
    let p = floor(x - 2.0 * unit) + step * (f32(i) + 0.5);
    return vec2f(p, pn_catmull_rom((p - x) / unit));
}

// A palette param: `count` colours, linear, straight alpha. Passed by value, so it is small: its
// colours stay in the uniform and `first` says where they start. The functions that read them
// come with `params` (`PALETTE_FUNCTIONS`).
struct PnPalette { count: i32, first: i32, _pn1: i32, _pn2: i32 }
"#;

/// The functions that read a palette's colours. Only a shader with a palette param gets them,
/// because `_pn_colours` exists only then. The colours are indexed in the uniform itself:
/// copying them into a `var` for every call costs more than the rest of many shaders.
const PALETTE_FUNCTIONS: &str = r#"
fn pn_palette(p: PnPalette, i: i32) -> vec4f {
    let n = clamp(p.count, 1, 32);
    return params._pn_colours[p.first + ((i % n) + n) % n];
}

fn pn_colormap(p: PnPalette, t: f32) -> vec4f {
    let n = clamp(p.count, 1, 32);
    let x = clamp(t, 0.0, 1.0) * f32(n - 1);
    let i = clamp(i32(floor(x)), 0, n - 1);
    let j = min(i + 1, n - 1);
    return mix(params._pn_colours[p.first + i], params._pn_colours[p.first + j], x - f32(i));
}

fn pn_band(p: PnPalette, t: f32) -> vec4f {
    let n = clamp(p.count, 1, 32);
    return params._pn_colours[p.first + clamp(i32(floor(clamp(t, 0.0, 1.0) * f32(n))), 0, n - 1)];
}
"#;

/// Passes recorded to go out together, at the latest when [`Batch::submit`] is called: for a
/// node that wants its passes on the GPU at once rather than at the end of the cook pass (a
/// simulation starting a long job, say), or that runs on a thread of its own. Inside the cook
/// pass plain [`Pass::render`] calls are collected anyway. Dropped without [`Batch::submit`],
/// the passes go out with the next submission.
pub struct Batch<'a> {
    gpu: &'a Gpu,
    label: String,
    _deferral: Deferral<'a>,
}

impl<'a> Batch<'a> {
    pub fn new(gpu: &'a Gpu, label: &str) -> Self {
        Self { gpu, label: label.to_string(), _deferral: gpu.defer() }
    }

    /// Submits the passes, after everything recorded before them, and tells without blocking
    /// when they have finished on the GPU.
    pub(crate) fn gpu(&self) -> &'a Gpu {
        self.gpu
    }

    pub fn submit(self) -> Done {
        self.gpu.done()
    }
}

/// The bind group and pipeline layouts every pass shares, plus samplers and a stand-in for
/// unconnected inputs.
pub(crate) struct Layouts {
    /// The three uniforms, at dynamic offsets into a block of uniform memory ([`crate::deferred`]).
    pub(crate) group0: wgpu::BindGroupLayout,
    group1: wgpu::BindGroupLayout,
    pipeline: wgpu::PipelineLayout,
    samplers: [wgpu::Sampler; 3],
    empty: wgpu::TextureView,
    /// Bytes between the starts of two uniforms in a block.
    pub(crate) uniform_align: u64,
}

impl Layouts {
    pub(crate) fn new(device: &wgpu::Device) -> Self {
        // Compute programs ([`crate::compute`]) share these globals.
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: true,
                min_binding_size: None,
            },
            count: None,
        };
        let group0 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass globals"),
            entries: &[uniform(0), uniform(1), uniform(2)],
        });
        let mut entries: Vec<wgpu::BindGroupLayoutEntry> = (0..INPUTS as u32)
            .map(|binding| wgpu::BindGroupLayoutEntry {
                binding,
                visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            })
            .collect();
        entries.extend((0..3).map(|i| wgpu::BindGroupLayoutEntry {
            binding: INPUTS as u32 + i,
            visibility: wgpu::ShaderStages::FRAGMENT.union(wgpu::ShaderStages::COMPUTE),
            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            count: None,
        }));
        let group1 = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pass inputs"),
            entries: &entries,
        });
        let pipeline = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pass"),
            bind_group_layouts: &[Some(&group0), Some(&group1)],
            immediate_size: 0,
        });
        let sampler = |mode, label| {
            device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some(label),
                address_mode_u: mode,
                address_mode_v: mode,
                address_mode_w: mode,
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                ..Default::default()
            })
        };
        let samplers = [
            sampler(wgpu::AddressMode::ClampToEdge, "clamp"),
            sampler(wgpu::AddressMode::Repeat, "repeat"),
            sampler(wgpu::AddressMode::MirrorRepeat, "mirror"),
        ];
        // wgpu zero-initialises resources: transparent black.
        let empty = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("unconnected input"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: FORMAT,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&wgpu::TextureViewDescriptor::default());
        let uniform_align = u64::from(device.limits().min_uniform_buffer_offset_alignment.max(16));
        Self { group0, group1, pipeline, samplers, empty, uniform_align }
    }
}

/// Where a declared parameter lives in the `params` uniform.
#[derive(Clone, Debug)]
pub(crate) struct Field {
    spec: ParamSpec,
    offset: u32,
    /// For a palette: its number among the shader's palettes, and where its colours start.
    palette: Option<(u32, u32)>,
}

/// What a pass needs per render besides its target.
pub struct PassInput<'a> {
    /// Up to [`INPUTS`] textures, `None` (or missing) for unconnected ones.
    pub inputs: &'a [Option<&'a Tex>],
    pub seconds: f64,
    pub frame: i64,
    /// The value of a declared parameter; `None` (or a value the spec refuses) means its
    /// default.
    pub param: &'a dyn Fn(&str) -> Option<Value>,
}

/// naga's message with its box-drawing frame (`┌─`, `│`, `╰`) in ASCII: the UI font has no
/// glyphs for those, so they showed as boxes. Everything else is kept.
pub(crate) fn ascii_frame(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '─' | '━' | '═' | '╌' | '╍' | '┄' | '┅' | '┈' | '┉' => '-',
            '│' | '┃' | '║' | '╎' | '╏' | '┆' | '┇' | '┊' | '┋' => '|',
            '·' => ':',
            '\u{2500}'..='\u{257f}' => '+',
            c => c,
        })
        .collect()
}

/// The message for a pipeline that wgpu refused after naga had accepted the shader. On Direct3D
/// 12 that is mostly the FXC compiler refusing the HLSL that naga wrote. wgpu wraps its words in
/// layers of context and prefixes every line with a made-up path; the message keeps the
/// compiler's lines and says that their line numbers count the HLSL.
pub(crate) fn pipeline_error(label: &str, wgpu: &str) -> String {
    const MARK: &str = "D3DCompile error";
    let Some(at) = wgpu.find(MARK) else { return format!("{label}: {wgpu}") };
    // `FXC D3DCompile error (Unspecified error (0x80004005)): <the compiler's lines>`
    let rest = &wgpu[at + MARK.len()..];
    let lines = rest.find("): ").map_or(rest, |i| &rest[i + 3..]);
    let mut out =
        format!("{label}: the Direct3D shader compiler (FXC) refused this shader. naga accepted it.");
    // The compiler's text may end in a NUL.
    let trim = |l: &str| l.trim_matches(|c: char| c.is_whitespace() || c.is_control()).to_string();
    for line in lines.lines().map(trim).filter(|l| !l.is_empty()) {
        out.push('\n');
        out.push_str(&hlsl_line(&line));
    }
    out.push_str("\nThe line numbers count lines of the HLSL that naga wrote, not of the WGSL file.");
    if ["X3507", "X4000", "X8000"].iter().any(|code| lines.contains(code)) {
        out.push_str(
            "\nA frequent cause: a return inside switch cases or loops. Give the function one result variable, use if and else if, and return once at its end.",
        );
    }
    out
}

/// `E:\dir\a.wgsl(89,11-33): error X3507: ...` as `HLSL line 89: error X3507: ...`.
fn hlsl_line(line: &str) -> String {
    let Some(colon) = line.find("): ") else { return line.to_string() };
    let head = &line[..colon];
    let Some(open) = head.rfind('(') else { return line.to_string() };
    let position = &head[open + 1..];
    let row = position.split(',').next().unwrap_or("");
    if row.is_empty() || !row.bytes().all(|b| b.is_ascii_digit()) {
        return line.to_string();
    }
    format!("HLSL line {row}: {}", &line[colon + 3..])
}

/// A compiled fullscreen pass, or a compute pass of the same conventions.
pub struct Pass {
    label: String,
    pipeline: Pipeline,
    params: Vec<ParamSpec>,
    fields: Vec<Field>,
    uniform_size: u64,
    uses_time: bool,
    uses_input: [bool; INPUTS],
    /// The `@location`s `main` writes: one target each.
    writes: [bool; OUTPUTS],
    /// What it renders into: [`FORMAT`], [`FLOAT_FORMAT`] for state kept in 32-bit floats, or
    /// [`crate::BYTE_FORMAT`] to save memory.
    format: wgpu::TextureFormat,
    /// Bind groups of the inputs used lately: making one costs about a fifth of a pass.
    inputs: Arc<InputGroups>,
    /// The warning about arrays read by a loop index ([`crate::loop_reads`]), when there is one.
    slow_reads: Option<String>,
}

/// What a [`Pass`] runs.
enum Pipeline {
    Render(wgpu::RenderPipeline),
    Compute(Box<ComputePass>),
}

/// A compute `main` and what dispatching it needs besides the pass's inputs.
struct ComputePass {
    pipeline: wgpu::ComputePipeline,
    /// `@group(2)`: the outputs `main` writes, nothing for the others.
    outputs: wgpu::BindGroupLayout,
    workgroup: [u32; 3],
    dispatch: Dispatch,
    /// For an 8-bit pass: the half-float textures `main` writes, one per output, copied into the
    /// 8-bit targets after the dispatch.
    scratch: Mutex<[Option<Tex>; OUTPUTS]>,
    /// Output bind groups used lately, by the textures they bind.
    groups: Mutex<Vec<([Option<TexKey>; OUTPUTS], wgpu::BindGroup)>>,
}

/// Output bind groups a compute pass keeps: its outputs circulate through two or three textures
/// each.
const OUTPUT_GROUPS: usize = 8;

/// The whole WGSL a pass compiles: `source` first, so naga's line numbers are its lines, then
/// the prelude, the params' struct and, for a compute `main`, its outputs in `storage`.
pub(crate) fn full_source(source: &str, params: &[ParamSpec], storage: wgpu::TextureFormat) -> String {
    let outputs = if has_compute(source) { storage_outputs(storage) } else { String::new() };
    format!("{source}\n{PRELUDE}{outputs}{SHARED}{PRELUDE_REST}{}", params_wgsl(params))
}

/// Whether `source` has a compute entry point: `@compute` outside comments. Such a source gets
/// the compute prelude, with the storage outputs; which stage `main` has decides the rest.
fn has_compute(source: &str) -> bool {
    let mut rest = source;
    while let Some(at) = rest.find(['/', '@']) {
        let tail = &rest[at..];
        if tail.starts_with("//") {
            rest = tail.find('\n').map_or("", |n| &tail[n..]);
        } else if tail.starts_with("/*") {
            rest = tail.find("*/").map_or("", |n| &tail[n + 2..]);
        } else if let Some(after) = tail.strip_prefix("@compute") {
            if !after.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
                return true;
            }
            rest = after;
        } else {
            rest = &tail[1..];
        }
    }
    false
}

/// The declarations of a compute pass's outputs, storage of `format`.
fn storage_outputs(format: wgpu::TextureFormat) -> String {
    let name = if format == FLOAT_FORMAT { "rgba32float" } else { "rgba16float" };
    (0..OUTPUTS)
        .map(|k| {
            format!("@group({OUTPUT_GROUP}) @binding({k}) var out{k}: texture_storage_2d<{name}, write>;\n")
        })
        .collect()
}

/// A compiler message for a compute shader, with a hint where it uses what only a fragment
/// shader has. naga says no more than "Uses operations forbidden at this stage" then, so the
/// hint names the first line of `source` that calls such a function.
fn compute_hint(message: String, source: &str) -> String {
    const FRAGMENT_ONLY: [&str; 9] = [
        "textureSample(",
        "textureSampleBias(",
        "textureSampleCompare(",
        "dpdx",
        "dpdy",
        "fwidth",
        "discard",
        "textureSample (",
        "textureSampleBias (",
    ];
    if !message.contains("forbidden at this stage") {
        return message;
    }
    let found = source.lines().enumerate().find_map(|(i, line)| {
        let code = line.split("//").next().unwrap_or("");
        FRAGMENT_ONLY.iter().find(|f| code.contains(*f)).map(|f| (i + 1, f.trim_end_matches([' ', '('])))
    });
    let at = found.map_or(String::new(), |(line, name)| format!(" Line {line} calls {name}."));
    format!(
        "{}\nA compute shader cannot use textureSample, textureSampleBias, dpdx, dpdy, fwidth or discard: they need a fragment shader.{at} Read inputs with textureSampleLevel(t, s, uv, 0.0) or textureLoad",
        message.trim_end()
    )
}

impl ComputePass {
    /// The invocations along x and y for an output of `size`: [`Dispatch`]. An unwired input
    /// to dispatch over gives none.
    fn grid(&self, size: (u32, u32), inputs: &[Option<&Tex>]) -> [u32; 2] {
        match self.dispatch {
            Dispatch::Output => [size.0, size.1],
            Dispatch::Input(k) => {
                inputs.get(k).copied().flatten().map_or([0, 0], |t| [t.width(), t.height()])
            }
            Dispatch::Count(n) => [n, 1],
        }
    }

    /// The bind group of `outputs` (`None` where `main` writes nothing), made or kept.
    fn output_group(&self, gpu: &Gpu, outputs: &[Option<Tex>]) -> Result<wgpu::BindGroup, String> {
        let mut kept = lock(&self.groups);
        let matches = |keys: &[Option<TexKey>; OUTPUTS]| {
            keys.iter().enumerate().all(|(k, key)| match (key, outputs.get(k).and_then(Option::as_ref)) {
                (None, None) => true,
                (Some(key), Some(t)) => key.is(t),
                _ => false,
            })
        };
        if let Some(i) = kept.iter().position(|(keys, _)| matches(keys)) {
            let g = kept.remove(i);
            let group = g.1.clone();
            kept.push(g);
            return Ok(group);
        }
        kept.retain(|(keys, _)| keys.iter().flatten().all(TexKey::alive));
        if kept.len() >= OUTPUT_GROUPS {
            kept.remove(0);
        }
        let entries: Vec<wgpu::BindGroupEntry<'_>> = outputs
            .iter()
            .zip(0u32..)
            .filter_map(|(t, binding)| {
                t.as_ref().map(|t| wgpu::BindGroupEntry {
                    binding,
                    // The dispatch that binds the group holds the write.
                    resource: wgpu::BindingResource::TextureView(t.sampled()),
                })
            })
            .collect();
        let (group, error) = gpu.scoped(|| {
            gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("tex.shader outputs"),
                layout: &self.outputs,
                entries: &entries,
            })
        });
        if let Some(e) = error {
            return Err(format!("cannot bind the outputs: {e}"));
        }
        let keys = std::array::from_fn(|k| outputs.get(k).and_then(Option::as_ref).map(Tex::key));
        kept.push((keys, group.clone()));
        Ok(group)
    }
}

/// The pipeline of a compute `main` of workgroup size `workgroup`, writing the outputs of
/// `writes` as storage of `storage`. `Err` in words for a workgroup larger than the device
/// takes, for no output written, and for a format the device cannot write as storage.
fn compute_pipeline(
    gpu: &Gpu,
    label: &str,
    full: &str,
    storage: wgpu::TextureFormat,
    workgroup: [u32; 3],
    writes: &[bool; OUTPUTS],
    dispatch: Dispatch,
) -> Result<ComputePass, Error> {
    let limits = gpu.device().limits();
    let most = [
        limits.max_compute_workgroup_size_x,
        limits.max_compute_workgroup_size_y,
        limits.max_compute_workgroup_size_z,
    ];
    let invocations = workgroup.iter().map(|n| u64::from(*n)).product::<u64>();
    let max_invocations = limits.max_compute_invocations_per_workgroup;
    if workgroup.iter().zip(most).any(|(s, m)| *s > m) || invocations > u64::from(max_invocations) {
        let ([x, y, z], [mx, my, mz]) = (workgroup, most);
        return Err(Error::new(format!(
            "{label}: main has @workgroup_size({x}, {y}, {z}); this GPU takes at most ({mx}, {my}, {mz}) and {max_invocations} invocations in all. (8, 8) suits most shaders"
        )));
    }
    if workgroup[2] != 1 {
        return Err(Error::new(format!(
            "{label}: main has @workgroup_size({}, {}, {}); a shader writes pictures, so the third size is 1 or left out",
            workgroup[0], workgroup[1], workgroup[2]
        )));
    }
    if !writes.iter().any(|w| *w) {
        return Err(Error::new(format!(
            "{label}: main writes no output; write the pictures with textureStore(out0, ...) to textureStore(out{}, ...)",
            OUTPUTS - 1
        )));
    }
    if !gpu.storage_writes(storage) {
        return Err(Error::new(format!("{label}: this GPU cannot write {storage:?} from a compute shader")));
    }
    let count = writes.iter().filter(|w| **w).count();
    let most_storage = limits.max_storage_textures_per_shader_stage;
    if u32::try_from(count).unwrap_or(u32::MAX) > most_storage {
        return Err(Error::new(format!(
            "{label}: main writes {count} outputs; this GPU lets a compute shader write {most_storage}"
        )));
    }
    let device = gpu.device();
    let entries: Vec<wgpu::BindGroupLayoutEntry> = writes
        .iter()
        .zip(0u32..)
        .filter(|(w, _)| **w)
        .map(|(_, binding)| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: storage,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        })
        .collect();
    let ((outputs, pipeline), error) = gpu.scoped(|| {
        let outputs = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tex.shader outputs"),
            entries: &entries,
        });
        let layouts = gpu.layouts();
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some(label),
            bind_group_layouts: &[Some(&layouts.group0), Some(&layouts.group1), Some(&outputs)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some(label),
            source: wgpu::ShaderSource::Wgsl(full.into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some(label),
            layout: Some(&layout),
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        (outputs, pipeline)
    });
    if let Some(e) = error {
        return Err(Error::new(pipeline_error(label, &e)));
    }
    Ok(ComputePass {
        pipeline,
        outputs,
        workgroup,
        dispatch,
        scratch: Mutex::new(Default::default()),
        groups: Mutex::new(Vec::new()),
    })
}

/// The input bind groups of one [`Pass`]. [`Gpu::poll`] sweeps out the dead ones now and then
/// ([`Gpu::sweep_bind_groups`]), also of passes no node uses any more.
pub(crate) type InputGroups = Mutex<Vec<InputGroup>>;

/// Input bind groups a [`Pass`] keeps. Built-in passes are shared by every node of their kind,
/// and each node's inputs usually circulate through two or three textures.
const INPUT_GROUPS: usize = 32;

/// The bind group of one set of inputs, `None` where unconnected.
pub(crate) struct InputGroup {
    inputs: [Option<TexKey>; INPUTS],
    group: wgpu::BindGroup,
}

impl InputGroup {
    fn matches(&self, inputs: &[Option<&Tex>]) -> bool {
        self.inputs.iter().enumerate().all(|(i, key)| match (key, inputs.get(i).copied().flatten()) {
            (None, None) => true,
            (Some(k), Some(t)) => k.is(t),
            _ => false,
        })
    }

    /// Whether every texture it binds is still held by someone besides the bind group.
    pub(crate) fn alive(&self) -> bool {
        self.inputs.iter().flatten().all(TexKey::alive)
    }
}

impl Pass {
    /// Compiles `source` (see the module docs) with `params`. The error text is meant for the
    /// person who wrote the shader: naga's message with the source line.
    pub fn compile(gpu: &Gpu, label: &str, source: &str, params: &[ParamSpec]) -> Result<Self, Error> {
        Self::compile_in(gpu, label, source, params, FORMAT)
    }

    /// [`Pass::compile`] for targets of `format`: [`FORMAT`], [`crate::BYTE_FORMAT`], or
    /// [`FLOAT_FORMAT`] where the device renders it ([`Gpu::float_targets`]). The format is part of the pipeline, so a pass
    /// renders into targets of its own format only.
    pub fn compile_in(
        gpu: &Gpu,
        label: &str,
        source: &str,
        params: &[ParamSpec],
        format: wgpu::TextureFormat,
    ) -> Result<Self, Error> {
        Self::compile_dispatch(gpu, label, source, params, format, Dispatch::Output)
    }

    /// [`Pass::compile_in`] of a fragment or a compute `main`, whichever the source has.
    /// `dispatch` is the header's `// @dispatch`; a fragment `main` refuses anything but
    /// [`Dispatch::Output`].
    pub fn compile_dispatch(
        gpu: &Gpu,
        label: &str,
        source: &str,
        params: &[ParamSpec],
        format: wgpu::TextureFormat,
        dispatch: Dispatch,
    ) -> Result<Self, Error> {
        if format == FLOAT_FORMAT && !gpu.float_targets() {
            return Err(Error::new(format!("{label}: this GPU cannot render into 32-bit floats")));
        }
        if !FORMATS.contains(&format) {
            return Err(Error::new(format!("{label}: a pass cannot render into {format:?}")));
        }
        let compute = has_compute(source);
        let storage = if format == BYTE_FORMAT { FORMAT } else { format };
        let full = full_source(source, params, storage);
        let message = |text: String| {
            if compute { compute_hint(ascii_frame(&text), source) } else { ascii_frame(&text) }
        };
        let module = naga::front::wgsl::parse_str(&full)
            .map_err(|e| Error::new(message(e.emit_to_string_with_path(&full, label))))?;
        let info = naga::valid::Validator::new(naga::valid::ValidationFlags::all(), Default::default())
            .validate(&module)
            .map_err(|e| Error::new(message(e.emit_to_string_with_path(&full, label))))?;
        let entry = module
            .entry_points
            .iter()
            .position(|e| {
                e.name == "main" && matches!(e.stage, naga::ShaderStage::Fragment | naga::ShaderStage::Compute)
            })
            .ok_or_else(|| {
                Error::new(if compute {
                    format!(
                        "{label}: no compute entry point `main`; write `@compute @workgroup_size(8, 8) fn main(@builtin(global_invocation_id) id: vec3u)`"
                    )
                } else {
                    format!(
                        "{label}: no fragment entry point; write `@fragment fn main(v: PnVertex) -> @location(0) vec4f`"
                    )
                })
            })?;
        let uses = |name: &str| {
            module
                .global_variables
                .iter()
                .any(|(h, g)| g.name.as_deref() == Some(name) && !info.get_entry_point(entry)[h].is_empty())
        };
        let slow_reads = crate::loop_reads::check(&module, &info, &full, source.len());
        let uses_time = uses("pn_time");
        let mut uses_input: [bool; INPUTS] = std::array::from_fn(|i| uses(&format!("in{i}")));
        let (fields, uniform_size) = layout(&module, params)?;
        let stage = module.entry_points.get(entry).map(|e| (e.stage, e.workgroup_size));
        let device = gpu.device();
        let (pipeline, writes) = match stage {
            Some((naga::ShaderStage::Compute, workgroup)) => {
                if let Dispatch::Input(k) = dispatch
                    && let Some(slot) = uses_input.get_mut(k)
                {
                    // The grid is that input's size: wait for it and show it, as for a read.
                    *slot = true;
                }
                let writes: [bool; OUTPUTS] = std::array::from_fn(|k| uses(&format!("out{k}")));
                let pass = compute_pipeline(gpu, label, &full, storage, workgroup, &writes, dispatch)?;
                (Pipeline::Compute(Box::new(pass)), writes)
            }
            _ => {
                if dispatch != Dispatch::Output {
                    return Err(Error::new(format!(
                        "{label}: `// @dispatch` is for compute shaders; this main is a fragment shader"
                    )));
                }
                let writes = written_locations(&module, entry, label)?;
                check_target_bytes(gpu, label, &writes, format)?;
                let targets: Vec<Option<wgpu::ColorTargetState>> = (0..target_count(&writes))
                    .map(|k| writes.get(k).copied().unwrap_or(false).then(|| format.into()))
                    .collect();
                let (pipeline, error) = gpu.scoped(|| {
                    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
                        label: Some(label),
                        source: wgpu::ShaderSource::Wgsl(full.as_str().into()),
                    });
                    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                        label: Some(label),
                        layout: Some(&gpu.layouts().pipeline),
                        vertex: wgpu::VertexState {
                            module: &module,
                            entry_point: Some("pn_vs"),
                            compilation_options: Default::default(),
                            buffers: &[],
                        },
                        primitive: wgpu::PrimitiveState::default(),
                        depth_stencil: None,
                        multisample: wgpu::MultisampleState::default(),
                        fragment: Some(wgpu::FragmentState {
                            module: &module,
                            entry_point: Some("main"),
                            compilation_options: Default::default(),
                            targets: &targets,
                        }),
                        multiview_mask: None,
                        cache: None,
                    })
                });
                if let Some(e) = error {
                    return Err(Error::new(pipeline_error(label, &e)));
                }
                (Pipeline::Render(pipeline), writes)
            }
        };
        if matches!(pipeline, Pipeline::Compute(_)) && format == BYTE_FORMAT {
            // The copies into the 8-bit targets compile now, not on the first cook.
            gpu.warm_copies()?;
        }
        Ok(Self {
            label: label.to_string(),
            pipeline,
            params: params.to_vec(),
            fields,
            uniform_size,
            uses_time,
            uses_input,
            writes,
            format,
            inputs: gpu.input_groups(),
            slow_reads,
        })
    }

    /// Whether `main` is a compute entry point.
    pub fn is_compute(&self) -> bool {
        matches!(self.pipeline, Pipeline::Compute(_))
    }

    /// Whether the targets must be storage textures ([`crate::TexRing::next_storage_in`]): for a
    /// compute pass, unless it is 8-bit (it writes its own half floats and copies).
    pub fn storage_targets(&self) -> bool {
        self.is_compute() && self.format != BYTE_FORMAT
    }

    /// Bytes on the GPU of what the pass keeps besides its pipeline: an 8-bit compute pass's
    /// half-float textures.
    pub fn bytes(&self) -> u64 {
        match &self.pipeline {
            Pipeline::Compute(c) => lock(&c.scratch).iter().flatten().map(Tex::bytes).sum(),
            Pipeline::Render(_) => 0,
        }
    }

    /// Lets go of the textures [`Pass::bytes`] counts; the next dispatch makes them again.
    pub fn trim(&self) {
        if let Pipeline::Compute(c) = &self.pipeline {
            *lock(&c.scratch) = Default::default();
        }
    }

    /// The format of the targets it renders into.
    pub fn format(&self) -> wgpu::TextureFormat {
        self.format
    }

    pub fn params(&self) -> &[ParamSpec] {
        &self.params
    }

    /// A warning for the person who wrote the shader when its loops read several `var<private>`
    /// or function arrays by a changing index: Direct3D's DXC compiler makes that slow.
    pub fn slow_reads(&self) -> Option<&str> {
        self.slow_reads.as_deref()
    }

    /// Whether the shader reads `pn_time`.
    pub fn uses_time(&self) -> bool {
        self.uses_time
    }

    /// Whether the shader reads input `index`.
    pub fn uses_input(&self, index: usize) -> bool {
        self.uses_input.get(index).copied().unwrap_or(false)
    }

    /// Whether `main` writes `@location(index)`.
    pub fn writes_output(&self, index: usize) -> bool {
        self.writes.get(index).copied().unwrap_or(false)
    }

    /// How many targets the pass renders into: the highest `@location` `main` writes, plus one.
    /// A location it skips takes no target ([`Pass::render_targets`] gets `None` there).
    pub fn outputs(&self) -> usize {
        target_count(&self.writes)
    }

    /// Renders into `target` (cleared first). Submits at once, unless the calling thread
    /// defers ([`Gpu::defer`]). A validation error of the work (a target of the wrong format,
    /// say) is returned instead of reaching wgpu's global handler, so the node reports it.
    pub fn render(&self, gpu: &Gpu, target: &Tex, input: &PassInput<'_>) -> Result<(), Error> {
        self.render_targets(gpu, &[Some(target)], input, 0, 1)
    }

    /// [`Pass::render`] as pass `iteration` (from 0) of `iterations` that run one after the
    /// other in one cook; the shader reads both as `pn.iteration` and `pn.iterations`.
    pub fn render_iteration(
        &self,
        gpu: &Gpu,
        target: &Tex,
        input: &PassInput<'_>,
        iteration: u32,
        iterations: u32,
    ) -> Result<(), Error> {
        self.render_targets(gpu, &[Some(target)], input, iteration, iterations)
    }

    /// [`Pass::render_iteration`] into one target per `@location` `main` writes: `targets[k]`
    /// for `@location(k)`, `None` where `main` writes nothing, [`Pass::outputs`] of them. All of
    /// the pass's format and of one size.
    pub fn render_targets(
        &self,
        gpu: &Gpu,
        targets: &[Option<&Tex>],
        input: &PassInput<'_>,
        iteration: u32,
        iterations: u32,
    ) -> Result<(), Error> {
        match self.record(gpu, targets, input, [iteration, iterations]) {
            Some(e) => Err(Error::new(format!("{}: {e}", self.label))),
            None => Ok(()),
        }
    }

    /// Records rendering into `target` (cleared first) as part of `batch`. An error is logged.
    pub fn encode(&self, batch: &mut Batch<'_>, target: &Tex, input: &PassInput<'_>) {
        if let Some(e) = self.record(batch.gpu, &[Some(target)], input, [0, 1]) {
            log::error!("{} ({}): {e}", self.label, batch.label);
        }
    }

    /// `iteration` is the pass's number among the passes of one cook and their count
    /// (`pn.iteration`, `pn.iterations`).
    fn record(
        &self,
        gpu: &Gpu,
        targets: &[Option<&Tex>],
        input: &PassInput<'_>,
        iteration: [u32; 2],
    ) -> Option<String> {
        let n = self.outputs();
        let fits = |k: usize| targets.get(k).is_some_and(Option::is_some) == self.writes_output(k);
        if targets.len() != n || !(0..n).all(fits) {
            let written: Vec<String> = (0..n)
                .filter(|k| self.writes_output(*k))
                .map(|k| if self.is_compute() { format!("out{k}") } else { format!("@location({k})") })
                .collect();
            return Some(format!("the pass writes {} and got targets for others", written.join(", ")));
        }
        let Some(first) = targets.iter().flatten().next() else {
            return Some("the pass got no target".to_string());
        };
        for target in targets.iter().flatten() {
            if target.format() != self.format {
                return Some(format!(
                    "the pass renders into {:?}, the target is {:?}",
                    self.format,
                    target.format()
                ));
            }
            if target.size() != first.size() {
                return Some(format!(
                    "the targets differ in size: {:?} and {:?}",
                    first.size(),
                    target.size()
                ));
            }
            if self.storage_targets() && !target.is_storage() {
                return Some("a compute pass writes storage textures, the target is none".to_string());
            }
        }
        let (w, h) = first.size();
        let grid = match &self.pipeline {
            Pipeline::Compute(c) => c.grid((w, h), input.inputs),
            Pipeline::Render(_) => [w, h],
        };
        let words = |v: [f32; 4]| {
            let mut out = [0u8; 16];
            for (slot, x) in out.as_chunks_mut::<4>().0.iter_mut().zip(v) {
                slot.copy_from_slice(&x.to_le_bytes());
            }
            out
        };
        let mut frame = [0u8; crate::deferred::FRAME_BYTES as usize];
        frame[..16].copy_from_slice(&words([w as f32, h as f32, 1.0 / w as f32, 1.0 / h as f32]));
        for (slot, n) in frame[16..24].as_chunks_mut::<4>().0.iter_mut().zip(iteration) {
            slot.copy_from_slice(&i32::try_from(n).unwrap_or(i32::MAX).to_le_bytes());
        }
        for (slot, n) in frame[24..32].as_chunks_mut::<4>().0.iter_mut().zip(grid) {
            slot.copy_from_slice(&n.to_le_bytes());
        }
        let time = words(time_words(input.seconds, input.frame));
        let params = self.pack(input.param);
        let pipeline = match &self.pipeline {
            Pipeline::Render(p) => p,
            Pipeline::Compute(c) => {
                return self.dispatch(gpu, c, targets, input.inputs, [&frame, &time, &params], grid);
            }
        };
        let out: Vec<Option<Writing<'_>>> = targets.iter().map(|t| t.map(Tex::writing)).collect();
        gpu.record(&self.label, [&frame, &time, &params], |encoder, slots| {
            let group1 = self.input_group(gpu, input.inputs);
            let attachments: Vec<Option<wgpu::RenderPassColorAttachment<'_>>> = out
                .iter()
                .map(|t| {
                    t.as_ref().map(|target| wgpu::RenderPassColorAttachment {
                        view: target.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })
                })
                .collect();
            let mut rp = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some(&self.label),
                color_attachments: &attachments,
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            rp.set_pipeline(pipeline);
            rp.set_bind_group(0, &slots.group, &slots.offsets);
            rp.set_bind_group(1, &group1, &[]);
            rp.draw(0..3, 0..1);
        })
    }

    /// Records a compute pass: every output cleared, then `main` over `grid`, then for an
    /// 8-bit pass the copies of its half floats into `targets`.
    fn dispatch(
        &self,
        gpu: &Gpu,
        c: &ComputePass,
        targets: &[Option<&Tex>],
        inputs: &[Option<&Tex>],
        parts: [&[u8]; 3],
        grid: [u32; 2],
    ) -> Option<String> {
        let groups = [grid[0].div_ceil(c.workgroup[0].max(1)), grid[1].div_ceil(c.workgroup[1].max(1)), 1];
        let most = gpu.device().limits().max_compute_workgroups_per_dimension;
        if let Some((axis, n)) = groups.iter().enumerate().find(|(_, n)| **n > most) {
            let (along, size) = if axis == 0 { ("x", c.workgroup[0]) } else { ("y", c.workgroup[1]) };
            return Some(format!(
                "main over {} x {} invocations needs {n} workgroups of {size} along {along}, more than the {most} this GPU dispatches. Give main a larger @workgroup_size or dispatch fewer invocations",
                grid[0], grid[1]
            ));
        }
        let byte = self.format == BYTE_FORMAT;
        let written: Vec<Option<Tex>> = if byte {
            let Some(first) = targets.iter().flatten().next() else {
                return Some("the pass got no target".into());
            };
            let (w, h) = first.size();
            let mut scratch = lock(&c.scratch);
            let mut out = Vec::with_capacity(targets.len());
            for (k, slot) in scratch.iter_mut().enumerate() {
                if !targets.get(k).is_some_and(Option::is_some) {
                    *slot = None;
                    if k < targets.len() {
                        out.push(None);
                    }
                    continue;
                }
                if slot.as_ref().is_none_or(|t| t.size() != (w, h)) {
                    match Tex::new_storage(gpu, w, h, "tex.shader compute") {
                        Ok(t) => *slot = Some(t),
                        Err(e) => return Some(e.0),
                    }
                }
                out.push(slot.clone());
            }
            out
        } else {
            targets.iter().map(|t| t.cloned()).collect()
        };
        let group2 = match c.output_group(gpu, &written) {
            Ok(g) => g,
            Err(e) => return Some(e),
        };
        let out: Vec<Writing<'_>> = written.iter().flatten().map(Tex::writing).collect();
        let error = gpu.record(&self.label, parts, |encoder, slots| {
            let group1 = self.input_group(gpu, inputs);
            // Storage writes keep what the texture held where main writes nothing: clear first.
            for t in &out {
                let _clear = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("tex.shader clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: t.view(),
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            }
            let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some(&self.label),
                timestamp_writes: None,
            });
            cp.set_pipeline(&c.pipeline);
            cp.set_bind_group(0, &slots.group, &slots.offsets);
            cp.set_bind_group(1, &group1, &[]);
            cp.set_bind_group(OUTPUT_GROUP, &group2, &[]);
            if !groups.contains(&0) {
                cp.dispatch_workgroups(groups[0], groups[1], groups[2]);
            }
        });
        drop(out);
        if error.is_some() {
            return error;
        }
        if byte {
            for (from, to) in written.iter().zip(targets) {
                if let (Some(from), Some(to)) = (from, to)
                    && let Err(e) = gpu.copy(from, to)
                {
                    return Some(e.0);
                }
            }
        }
        None
    }

    /// The bind group of `inputs`, made or kept. Groups whose textures are gone otherwise are
    /// let go, so the cache keeps no texture alive for long.
    fn input_group(&self, gpu: &Gpu, inputs: &[Option<&Tex>]) -> wgpu::BindGroup {
        let mut kept = lock(&self.inputs);
        if let Some(i) = kept.iter().position(|g| g.matches(inputs)) {
            let g = kept.remove(i);
            let group = g.group.clone();
            kept.push(g);
            return group;
        }
        kept.retain(InputGroup::alive);
        if kept.len() >= INPUT_GROUPS {
            kept.remove(0);
        }
        let layouts = gpu.layouts();
        let view = |i: usize| match inputs.get(i).copied().flatten() {
            Some(t) => t.sampled(),
            None => &layouts.empty,
        };
        let [clamp, repeat, mirror] = &layouts.samplers;
        let mut entries: Vec<wgpu::BindGroupEntry<'_>> = (0..INPUTS)
            .map(|i| wgpu::BindGroupEntry {
                binding: i as u32,
                resource: wgpu::BindingResource::TextureView(view(i)),
            })
            .collect();
        for (i, sampler) in [clamp, repeat, mirror].into_iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: (INPUTS + i) as u32,
                resource: wgpu::BindingResource::Sampler(sampler),
            });
        }
        let group = gpu.device().create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pass inputs"),
            layout: &layouts.group1,
            entries: &entries,
        });
        let keys = std::array::from_fn(|i| inputs.get(i).copied().flatten().map(Tex::key));
        kept.push(InputGroup { inputs: keys, group: group.clone() });
        group
    }

    /// The `params` uniform: every declared value at its offset.
    fn pack(&self, param: &dyn Fn(&str) -> Option<Value>) -> Vec<u8> {
        pack(&self.fields, self.uniform_size, param)
    }
}

/// How many targets a pass with `writes` renders into: the highest location written, plus one.
fn target_count(writes: &[bool; OUTPUTS]) -> usize {
    writes.iter().rposition(|w| *w).map_or(0, |k| k + 1)
}

/// The `@location`s the fragment entry point `entry` of `module` returns: one vector at
/// `@location(0)`, or a struct of members at `@location(0)` to `@location(3)`. Built-in members
/// (`@builtin(frag_depth)`) are ignored.
fn written_locations(module: &naga::Module, entry: usize, label: &str) -> Result<[bool; OUTPUTS], Error> {
    let mut writes = [false; OUTPUTS];
    let no_output = || {
        Error::new(format!(
            "{label}: main returns no picture; write `-> @location(0) vec4f`, or a struct with `@location(0)` to `@location({})` members",
            OUTPUTS - 1
        ))
    };
    let Some(result) = module.entry_points.get(entry).and_then(|e| e.function.result.as_ref()) else {
        return Err(no_output());
    };
    let mut locations = Vec::new();
    match &result.binding {
        Some(naga::Binding::Location { location, .. }) => locations.push(*location),
        Some(naga::Binding::BuiltIn(_)) => {}
        None => {
            let inner = module.types.get_handle(result.ty).ok().map(|t| &t.inner);
            if let Some(naga::TypeInner::Struct { members, .. }) = inner {
                for m in members {
                    if let Some(naga::Binding::Location { location, .. }) = &m.binding {
                        locations.push(*location);
                    }
                }
            }
        }
    }
    for location in locations {
        match usize::try_from(location).ok().and_then(|k| writes.get_mut(k)) {
            Some(slot) => *slot = true,
            None => {
                return Err(Error::new(format!(
                    "{label}: main writes @location({location}); a shader has {OUTPUTS} outputs, @location(0) to @location({})",
                    OUTPUTS - 1
                )));
            }
        }
    }
    if !writes.iter().any(|w| *w) {
        return Err(no_output());
    }
    Ok(writes)
}

/// Bytes per pixel of `count` targets of `format` together, as wgpu counts them: each target's
/// cost, every target starting at a multiple of its component size.
fn target_bytes(count: usize, format: wgpu::TextureFormat) -> u32 {
    let cost = format.target_pixel_byte_cost().unwrap_or(16);
    let align = format.target_component_alignment().unwrap_or(4).max(1);
    (0..count).fold(0u32, |sum, _| sum.next_multiple_of(align).saturating_add(cost))
}

/// The bytes per pixel of all targets together must stay within the device's limit. Checked
/// here so the node says so in words, before wgpu refuses the pipeline.
fn check_target_bytes(
    gpu: &Gpu,
    label: &str,
    writes: &[bool; OUTPUTS],
    format: wgpu::TextureFormat,
) -> Result<(), Error> {
    let count = writes.iter().filter(|w| **w).count();
    let total = target_bytes(count, format);
    let limit = gpu.device().limits().max_color_attachment_bytes_per_sample;
    if total <= limit {
        return Ok(());
    }
    let most = (0..=OUTPUTS).take_while(|n| target_bytes(*n, format) <= limit).last().unwrap_or(0);
    let name = if format == FLOAT_FORMAT {
        "32f"
    } else if format == FORMAT {
        "16f"
    } else {
        "8"
    };
    Err(Error::new(format!(
        "{label}: {count} outputs in format {name} need {total} bytes per pixel. This GPU takes at most {limit}, which is {most} outputs in {name}. Write fewer outputs or choose a smaller format"
    )))
}

/// The `params` uniform of `size` bytes: every field's value at its offset, the default where
/// `param` has none or one that does not fit.
pub(crate) fn pack(fields: &[Field], size: u64, param: &dyn Fn(&str) -> Option<Value>) -> Vec<u8> {
    let mut out = vec![0u8; usize::try_from(size).unwrap_or(16)];
    for f in fields {
        let value =
            param(&f.spec.name).and_then(|v| f.spec.check(&v).ok()).unwrap_or_else(|| f.spec.default.clone());
        if let Some((number, colours_at)) = f.palette {
            let (head, colours) = palette_words(&value, number);
            put(&mut out, f.offset, &head);
            put(&mut out, colours_at, &colours);
        } else {
            put(&mut out, f.offset, &words(&f.spec, &value));
        }
    }
    out
}

fn put(out: &mut [u8], offset: u32, words: &[[u8; 4]]) {
    for (i, word) in words.iter().enumerate() {
        let at = offset as usize + i * 4;
        if let Some(slot) = out.get_mut(at..at + 4) {
            slot.copy_from_slice(word);
        }
    }
}

/// The 4-byte words of one value, little-endian.
fn words(spec: &ParamSpec, value: &Value) -> Vec<[u8; 4]> {
    match (&spec.kind, value) {
        (ParamKind::Bool, Value::Bool(b)) => vec![u32::from(*b).to_le_bytes()],
        (ParamKind::Int, v) => {
            let i = v.as_i64().unwrap_or(0).clamp(i64::from(i32::MIN), i64::from(i32::MAX));
            vec![(i as i32).to_le_bytes()]
        }
        (ParamKind::Choice(choices), Value::Text(t)) => {
            let i = choices.iter().position(|c| c == t).unwrap_or(0);
            vec![(i32::try_from(i).unwrap_or(0)).to_le_bytes()]
        }
        (ParamKind::Float | ParamKind::Vec(_) | ParamKind::Color, v) => {
            v.components().unwrap_or(&[]).iter().map(|x| (*x as f32).to_le_bytes()).collect()
        }
        _ => Vec::new(),
    }
}

/// A palette's words: its `PnPalette` (the count, the index of its first colour, two of padding)
/// and its [`palette::MAX_COLOURS`] colours. Names the built-in set does not know (the project's
/// own) resolve to nothing here: the node puts those in as hex colours before the pass reads them.
fn palette_words(value: &Value, number: u32) -> (Vec<[u8; 4]>, Vec<[u8; 4]>) {
    let colours = palette::resolve(value, &[]).ok().flatten().map(|p| p.colours).unwrap_or_default();
    let count = i32::try_from(colours.len().min(palette::MAX_COLOURS)).unwrap_or(0);
    let first = i32::try_from(number as usize * palette::MAX_COLOURS).unwrap_or(0);
    let head = vec![count.to_le_bytes(), first.to_le_bytes(), [0; 4], [0; 4]];
    let mut out = Vec::with_capacity(palette::MAX_COLOURS * 4);
    for i in 0..palette::MAX_COLOURS {
        let c = colours.get(i).copied().unwrap_or([0.0; 4]);
        out.extend(c.iter().map(|x| (*x as f32).to_le_bytes()));
    }
    (head, out)
}

/// The WGSL type of a parameter's field; `None` for text and files.
fn wgsl_type(spec: &ParamSpec) -> Option<&'static str> {
    Some(match spec.kind {
        ParamKind::Bool => "u32",
        ParamKind::Int | ParamKind::Choice(_) => "i32",
        ParamKind::Float => "f32",
        ParamKind::Vec(2) => "vec2f",
        ParamKind::Vec(3) => "vec3f",
        ParamKind::Vec(_) | ParamKind::Color => "vec4f",
        ParamKind::Palette => "PnPalette",
        ParamKind::Text | ParamKind::File { .. } => return None,
    })
}

/// `struct Params`, the choice constants and, with palettes, the functions that read them.
pub(crate) fn params_wgsl(params: &[ParamSpec]) -> String {
    let palettes = params.iter().filter(|p| matches!(p.kind, ParamKind::Palette)).count();
    let mut s = String::from("struct Params {\n");
    let mut any = false;
    for p in params {
        if let Some(ty) = wgsl_type(p) {
            // A struct in a uniform starts on a multiple of 16 bytes.
            let align = if matches!(p.kind, ParamKind::Palette) { "@align(16) " } else { "" };
            let _ = writeln!(s, "    {align}{}: {ty},", p.name);
            any = true;
        }
    }
    if !any {
        // WGSL structs cannot be empty.
        s.push_str("    _pn_unused: f32,\n");
    }
    if palettes > 0 {
        let _ = writeln!(s, "    _pn_colours: array<vec4f, {}>,", palettes * palette::MAX_COLOURS);
    }
    s.push_str("}\n");
    if palettes > 0 {
        s.push_str(PALETTE_FUNCTIONS);
    }
    for p in params {
        if let ParamKind::Choice(choices) = &p.kind {
            for (i, c) in choices.iter().enumerate() {
                if c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_') {
                    let _ = writeln!(s, "const {}_{c}: i32 = {i};", p.name);
                }
            }
        }
    }
    s
}

/// Field offsets and the uniform size, as naga lays out `struct Params`.
pub(crate) fn layout(module: &naga::Module, params: &[ParamSpec]) -> Result<(Vec<Field>, u64), Error> {
    let (members, span) = module
        .types
        .iter()
        .find_map(|(_, t)| match &t.inner {
            naga::TypeInner::Struct { members, span } if t.name.as_deref() == Some("Params") => {
                Some((members, *span))
            }
            _ => None,
        })
        .ok_or_else(|| Error::new("the shader must not declare its own `Params`"))?;
    let colours = members.iter().find(|m| m.name.as_deref() == Some("_pn_colours")).map_or(0, |m| m.offset);
    let mut palettes = 0u32;
    let mut fields = Vec::new();
    for p in params.iter().filter(|p| wgsl_type(p).is_some()) {
        let m = members
            .iter()
            .find(|m| m.name.as_deref() == Some(p.name.as_str()))
            .ok_or_else(|| Error::new(format!("param `{}` is missing from `Params`", p.name)))?;
        let palette = matches!(p.kind, ParamKind::Palette).then(|| {
            let number = palettes;
            palettes += 1;
            let bytes_per_palette = u32::try_from(palette::MAX_COLOURS * 16).unwrap_or(u32::MAX);
            (number, colours.saturating_add(number.saturating_mul(bytes_per_palette)))
        });
        fields.push(Field { spec: p.clone(), offset: m.offset, palette });
    }
    // Uniform buffers are bound in multiples of 16 bytes.
    Ok((fields, u64::from(span).div_ceil(16).max(1) * 16))
}

/// Identifies a pass for [`Gpu::cached_pass`].
pub(crate) fn cache_key(source: &str, params: &[ParamSpec]) -> u64 {
    let mut h = DefaultHasher::new();
    source.hash(&mut h);
    format!("{params:?}").hash(&mut h);
    h.finish()
}

/// [`cache_key`] of a pass rendering into `format`: the format is part of the pipeline, so
/// passes of one source for different formats are different passes.
pub(crate) fn cache_key_in(source: &str, params: &[ParamSpec], format: wgpu::TextureFormat) -> u64 {
    let mut h = DefaultHasher::new();
    source.hash(&mut h);
    format!("{params:?}").hash(&mut h);
    format.hash(&mut h);
    h.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::gpu;

    const GRADIENT: &str = "
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    return vec4f(v.uv.x * params.gain, v.uv.y, params.tint.b, 1.0);
}";

    fn specs() -> Vec<ParamSpec> {
        vec![
            ParamSpec::float("gain", 1.0),
            ParamSpec::text("label", ""),
            ParamSpec::bool("flag", false),
            ParamSpec::color("tint", [0.0, 0.0, 0.25, 1.0]),
            ParamSpec::choice("mode", &["a", "b"]),
        ]
    }

    #[test]
    fn layout_follows_wgsl_alignment() {
        let full = format!("{GRADIENT}\n{PRELUDE}{SHARED}{PRELUDE_REST}{}", params_wgsl(&specs()));
        assert!(full.contains("const mode_b: i32 = 1;"));
        let module = naga::front::wgsl::parse_str(&full).unwrap();
        let (fields, size) = layout(&module, &specs()).unwrap();
        let offsets: Vec<(&str, u32)> = fields.iter().map(|f| (f.spec.name.as_str(), f.offset)).collect();
        // gain f32 at 0, flag u32 at 4, tint vec4f aligned to 16, mode i32 after it.
        assert_eq!(offsets, [("gain", 0), ("flag", 4), ("tint", 16), ("mode", 32)]);
        assert_eq!(size, 48);
    }

    #[test]
    fn compute_shows_outside_comments_only() {
        assert!(has_compute("@compute @workgroup_size(8, 8) fn main() {}"));
        assert!(has_compute("// a note\n/* block */ @compute\n@workgroup_size(1) fn main() {}"));
        assert!(!has_compute("// @compute some day\n@fragment fn main() {}"));
        assert!(!has_compute("/* @compute */ @fragment fn main() {}"));
        assert!(!has_compute("@computed"));
        assert!(!has_compute(""));
    }

    #[test]
    fn the_error_frame_becomes_ascii() {
        let naga = "error: no definition in scope\n  ┌─ a.wgsl:3:10\n  │\n3 │   return nope;\n  │          ^^^^ here\n  ·\n  ╰── end";
        assert_eq!(
            ascii_frame(naga),
            "error: no definition in scope\n  +- a.wgsl:3:10\n  |\n3 |   return nope;\n  |          ^^^^ here\n  :\n  +-- end"
        );
        assert_eq!(ascii_frame("ä ├┬┤"), "ä +++");
    }

    #[test]
    fn a_refusal_of_fxc_keeps_the_compilers_lines() {
        // As wgpu 30 words it on Direct3D 12.
        let wgpu = "Validation Error\n\nCaused by:\n  In Device::create_render_pipeline, label = 'step.wgsl'\n    Internal error in ShaderStages(FRAGMENT) shader: FXC D3DCompile error (Unspecified error (0x80004005)): E:\\work\\step.wgsl(111,13-23): warning X4000: use of potentially uninitialized variable (seeded)\nerror X8000: Validation Error: source component 3 in temp r0 not initialized. Opcode #62 (count is 1-based)\n\0\n ";
        let e = pipeline_error("step.wgsl", wgpu);
        assert!(e.starts_with("step.wgsl: the Direct3D shader compiler (FXC) refused this shader."), "{e}");
        assert!(
            e.contains(
                "\nHLSL line 111: warning X4000: use of potentially uninitialized variable (seeded)\n"
            ),
            "{e}"
        );
        assert!(e.contains("\nerror X8000: Validation Error: source component 3"), "{e}");
        assert!(e.contains("one result variable"), "{e}");
        assert!(!e.contains("Caused by") && !e.contains("E:\\work") && !e.contains('\0'), "{e}");
        assert!(e.ends_with("return once at its end."), "{e}");
        // Anything else is passed on as wgpu words it.
        assert_eq!(pipeline_error("a.wgsl", "Validation Error: x"), "a.wgsl: Validation Error: x");
        assert_eq!(hlsl_line("no position here"), "no position here");
    }

    #[test]
    fn compile_errors_point_at_the_source_line() {
        let Some(gpu) = gpu() else { return };
        let e = Pass::compile(
            &gpu,
            "broken.wgsl",
            "@fragment\nfn main(v: PnVertex) -> @location(0) vec4f {\n  return nope;\n}",
            &[],
        )
        .err()
        .unwrap();
        assert!(e.0.contains("broken.wgsl:3"), "{e}");
        assert!(e.0.is_ascii(), "{e}");
        let e = Pass::compile(&gpu, "x", "fn f() {}", &[]).err().unwrap();
        assert!(e.0.contains("no fragment entry point"), "{e}");
    }

    #[test]
    fn renders_and_detects_what_it_reads() {
        let Some(gpu) = gpu() else { return };
        let pass = Pass::compile(&gpu, "gradient", GRADIENT, &specs()).unwrap();
        assert!(!pass.uses_time());
        assert!(!pass.uses_input(0));
        let target = Tex::new(&gpu, 4, 2, "t").unwrap();
        let gain = |name: &str| (name == "gain").then_some(Value::Float(2.0));
        pass.render(&gpu, &target, &PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &gain }).unwrap();
        let px = gpu.read(&target).unwrap();
        // Pixel centres: x = 0.125, 0.375, ...; times gain 2.
        let [r, g, b, a] = px.get(1, 1).unwrap();
        assert!((r - 0.75).abs() < 1e-3 && (g - 0.75).abs() < 1e-3 && (b - 0.25).abs() < 1e-3 && a == 1.0);
        let timed = Pass::compile(
            &gpu,
            "timed",
            "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return textureSample(in1, pn_clamp, v.uv) + pn_time.seconds; }",
            &[],
        )
        .unwrap();
        assert!(timed.uses_time() && timed.uses_input(1) && !timed.uses_input(0));
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn frames_beyond_a_floats_whole_numbers_keep_one_of_their_own() {
        let frame = |n: i64| time_words(0.0, n)[1];
        let top = 1i64 << 24;
        for n in [0, 1, 5, top - 1] {
            assert_eq!(frame(n) as i64, n);
        }
        for n in (top - 3..top + 5).chain(5 * top - 3..5 * top + 5) {
            assert_ne!(frame(n), frame(n + 1), "{n}");
            assert_eq!(frame(n) as i64 % 2, n % 2, "odd and even alternate at {n}");
            assert!(frame(n) > 0.0);
        }
        assert_eq!(time_words(f64::NAN, 1)[0], 0.0);
    }

    /// `pn_cycle` and `pn_drift` against the same product in 64 bits, up to a year of show.
    #[test]
    fn drift_keeps_its_fraction_at_any_show_time() {
        let Some(gpu) = gpu() else { return };
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            let d = pn_drift(params.rate);
            return vec4f(f32(d.cell >> 12u), f32(d.cell & 4095), d.part, pn_cycle(params.rate));
        }";
        let pass =
            Pass::compile_in(&gpu, "drift", src, &[ParamSpec::float("rate", 1.0)], crate::FLOAT_FORMAT);
        let pass = pass.unwrap();
        assert!(pass.uses_time(), "a shader that only calls pn_cycle cooks every frame");
        let target = Tex::new_in(&gpu, 1, 1, crate::FLOAT_FORMAT, "t").unwrap();
        for seconds in [0.0, 0.35, 59.99, 7201.0 + 1.0 / 60.0, 259_200.0 + 1.0 / 60.0, 3.15e7 + 0.123, -2.75]
        {
            for rate in [0.0f32, 0.3, 1.0, -0.7, 13.0, 0.0101, 29.37, -1e-3, 400.25] {
                let value = |_: &str| Some(Value::Float(f64::from(rate)));
                pass.render(&gpu, &target, &PassInput { inputs: &[], seconds, frame: 0, param: &value })
                    .unwrap();
                let [high, low, part, cycle] = gpu.read(&target).unwrap().get(0, 0).unwrap();
                let got = f64::from(high) * 4096.0 + f64::from(low) + f64::from(part);
                let want = seconds * f64::from(rate);
                // The rate's fraction has 32 bits: 2^-32 per second, 0.008 after a year.
                let near = 2e-6 * f64::from(rate).abs().max(1.0) + seconds.abs() / 4294967296.0;
                // The whole number has 32 bits too, and starts again beyond them.
                let off = got - want;
                let off = off - (off / 4294967296.0).round() * 4294967296.0;
                assert!(off.abs() <= near, "{seconds} s at {rate}: {got}, not {want}");
                assert!((0.0..=1.0).contains(&part) && part == cycle);
            }
        }
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn palettes_reach_the_shader() {
        let Some(gpu) = gpu() else { return };
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            if (v.uv.y < 0.5) { return pn_palette(params.p, i32(v.uv.x * 4.0) + 4 * params.n); }
            return vec4f(pn_colormap(params.p, v.uv.x).rgb, f32(params.p.count) / 8.0);
        }";
        let specs = [ParamSpec::int("n", 0), ParamSpec::palette("p", "")];
        let pass = Pass::compile(&gpu, "palette", src, &specs).unwrap();
        let target = Tex::new(&gpu, 4, 2, "t").unwrap();
        let value = |name: &str| match name {
            "p" => Some(Value::Text("ff0000 00ff00 0000ff ffffff".into())),
            "n" => Some(Value::Int(-3)),
            _ => None,
        };
        pass.render(&gpu, &target, &PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &value })
            .unwrap();
        let px = gpu.read(&target).unwrap();
        // Top row: colours 0..3, shifted by -12 (wraps to the same).
        assert_eq!(px.get(0, 0).unwrap(), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(px.get(2, 0).unwrap(), [0.0, 0.0, 1.0, 1.0]);
        // Bottom row: x = 0.375 is 1.125 of the way, between green and blue; alpha the count / 8.
        let [r, g, b, a] = px.get(1, 1).unwrap();
        assert!(r.abs() < 1e-3 && (g - 0.875).abs() < 2e-3 && (b - 0.125).abs() < 2e-3, "{r} {g} {b}");
        assert!((a - 0.5).abs() < 1e-3);
        // A built-in name, and an empty palette (count 0).
        let blood = |name: &str| (name == "p").then(|| Value::Text("blood".into()));
        pass.render(&gpu, &target, &PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &blood })
            .unwrap();
        let [r, ..] = gpu.read(&target).unwrap().get(0, 0).unwrap();
        assert!((r - palette::to_linear(f64::from(0x31) / 255.0) as f32).abs() < 1e-3);
        let none = |_: &str| None;
        pass.render(&gpu, &target, &PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &none }).unwrap();
        assert_eq!(gpu.read(&target).unwrap().get(0, 1).unwrap()[3], 0.0);
        assert_eq!(gpu.errors().count, 0);
    }

    /// Each palette finds its own colours wherever it sits among the params.
    #[test]
    fn several_palettes_keep_their_own_colours() {
        let Some(gpu) = gpu() else { return };
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            switch i32(v.uv.x * 4.0) {
                case 0: { return pn_palette(params.a, -1); }
                case 1: { return pn_colormap(params.b, 1.0); }
                case 2: { return pn_band(params.c, 0.0); }
                default: {
                    return vec4f(f32(params.a.count), f32(params.b.count), f32(params.c.count), params.gain) / 4.0;
                }
            }
        }";
        let specs = [
            ParamSpec::palette("a", ""),
            ParamSpec::float("gain", 1.0),
            ParamSpec::palette("b", ""),
            ParamSpec::palette("c", ""),
        ];
        let pass = Pass::compile(&gpu, "palettes", src, &specs).unwrap();
        let target = Tex::new(&gpu, 4, 1, "t").unwrap();
        let value = |name: &str| match name {
            "a" => Some(Value::Text("ff0000 00ff00".into())),
            "b" => Some(Value::Text("00ff00 0000ff ff0000".into())),
            "c" => Some(Value::Text("0000ff".into())),
            "gain" => Some(Value::Float(2.0)),
            _ => None,
        };
        pass.render(&gpu, &target, &PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &value })
            .unwrap();
        let px = gpu.read(&target).unwrap();
        // Colour -1 of a, wrapped: the last of its two.
        assert_eq!(px.get(0, 0).unwrap(), [0.0, 1.0, 0.0, 1.0]);
        assert_eq!(px.get(1, 0).unwrap(), [1.0, 0.0, 0.0, 1.0]);
        assert_eq!(px.get(2, 0).unwrap(), [0.0, 0.0, 1.0, 1.0]);
        assert_eq!(px.get(3, 0).unwrap(), [0.5, 0.75, 0.25, 0.5]);
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn a_pass_keeps_32_bit_floats_where_the_device_renders_them() {
        let Some(gpu) = gpu() else { return };
        assert!(gpu.float_targets(), "WARP filters and renders 32-bit floats");
        // 1 + 1/8192 and 1234.567 do not fit half floats; a 32-bit target keeps them.
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            return vec4f(1.0 + 1.0 / 8192.0, -3.0e-5, 1234.567, v.uv.x);
        }";
        let pass = Pass::compile_in(&gpu, "float", src, &[], FLOAT_FORMAT).unwrap();
        assert_eq!(pass.format(), FLOAT_FORMAT);
        let none = |_: &str| None;
        let input = PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &none };
        let target = Tex::new_float(&gpu, 4, 2, "t").unwrap();
        pass.render(&gpu, &target, &input).unwrap();
        let px = gpu.read(&target).unwrap();
        assert_eq!(px.get(1, 0).unwrap(), [1.0 + 1.0 / 8192.0, -3.0e-5, 1234.567, 0.375]);
        // The same shader into half floats rounds.
        let half_pass = Pass::compile(&gpu, "half", src, &[]).unwrap();
        let half = Tex::new(&gpu, 4, 2, "h").unwrap();
        half_pass.render(&gpu, &half, &input).unwrap();
        assert_eq!(gpu.read(&half).unwrap().get(1, 0).unwrap()[0], 1.0);
        // A pass renders into its own format only.
        let e = pass.render(&gpu, &half, &input).unwrap_err();
        assert!(e.0.contains("renders into Rgba32Float, the target is Rgba16Float"), "{e}");
        assert!(half_pass.render(&gpu, &target, &input).is_err());
        // State files read the rows as stored: 16 bytes a pixel.
        let read = gpu.read_async_exact(&[&target, &half], &mut crate::ReadPool::default()).unwrap();
        assert_eq!(read.wait(&gpu, std::time::Duration::from_secs(10)), crate::ReadState::Ready);
        assert_eq!((read.pixel_bytes(0), read.pixel_bytes(1)), (Some(16), Some(8)));
        let mut rows = Vec::new();
        read.rows(0, |r| -> Result<(), ()> {
            rows.extend_from_slice(r);
            Ok(())
        })
        .unwrap();
        assert_eq!(rows.len(), 4 * 2 * 16);
        let back = gpu.upload_rgba32f(4, 2, &rows, "back").unwrap();
        assert_eq!(back.format(), FLOAT_FORMAT);
        assert_eq!(gpu.read(&back).unwrap().data, px.data);
        assert!(gpu.upload_rgba32f(4, 1, &rows, "short").is_err());
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn a_pass_writes_8_bit_srgb_and_every_pass_still_sees_linear_light() {
        use crate::BYTE_FORMAT;
        let Some(gpu) = gpu() else { return };
        // 0.5 linear is stored as sRGB 188 and decoded back to 0.5 within the step of 8 bits
        // there (about 0.004). Values beyond 0..1 clamp.
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            return vec4f(0.5, 2.0, -1.0, 0.25);
        }";
        let pass = Pass::compile_in(&gpu, "byte", src, &[], BYTE_FORMAT).unwrap();
        assert_eq!(pass.format(), BYTE_FORMAT);
        let none = |_: &str| None;
        let input = PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &none };
        let target = Tex::new_in(&gpu, 3, 2, BYTE_FORMAT, "b").unwrap();
        assert_eq!((target.pixel_bytes(), target.bytes()), (4, 3 * 2 * 4));
        pass.render(&gpu, &target, &input).unwrap();
        let close = |got: [f32; 4], want: [f32; 4]| {
            assert!(got.iter().zip(want).all(|(g, w)| (g - w).abs() < 0.004), "{got:?} against {want:?}");
        };
        let px = gpu.read(&target).unwrap();
        close(px.get(2, 1).unwrap(), [0.5, 1.0, 0.0, 0.25]);
        // `read` decodes the stored bytes as sRGB on the CPU: had the hardware stored 0.5 as
        // 128 rather than encoding it, this would read about 0.216.
        // A pass of half floats samples it as linear light.
        let copy = "@fragment fn main(v: PnVertex) -> @location(0) vec4f {
            return textureLoad(in0, vec2i(v.pos.xy), 0);
        }";
        let half_pass = Pass::compile(&gpu, "half", copy, &[]).unwrap();
        let half = Tex::new(&gpu, 3, 2, "h").unwrap();
        let from = PassInput { inputs: &[Some(&target)], seconds: 0.0, frame: 0, param: &none };
        half_pass.render(&gpu, &half, &from).unwrap();
        close(gpu.read(&half).unwrap().get(0, 0).unwrap(), [0.5, 1.0, 0.0, 0.25]);
        // A pass renders into its own format only.
        assert!(pass.render(&gpu, &half, &input).is_err());
        assert!(half_pass.render(&gpu, &target, &from).is_err());
        // Copies convert in both directions; to_half and state files give half floats.
        let back = Tex::new_in(&gpu, 3, 2, BYTE_FORMAT, "back").unwrap();
        gpu.copy(&half, &back).unwrap();
        close(gpu.read(&back).unwrap().get(1, 1).unwrap(), [0.5, 1.0, 0.0, 0.25]);
        assert_eq!(gpu.to_half(&target).unwrap().format(), FORMAT);
        let read = gpu.read_async_exact(&[&target], &mut crate::ReadPool::default()).unwrap();
        assert_eq!(read.wait(&gpu, std::time::Duration::from_secs(10)), crate::ReadState::Ready);
        assert_eq!(read.pixel_bytes(0), Some(8));
        let mut rows = Vec::new();
        read.rows(0, |r| -> Result<(), ()> {
            rows.extend_from_slice(r);
            Ok(())
        })
        .unwrap();
        let restored = gpu.upload_rgba16f(3, 2, &mut rows, "restored").unwrap();
        close(gpu.read(&restored).unwrap().get(2, 0).unwrap(), [0.5, 1.0, 0.0, 0.25]);
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn the_pass_cache_keeps_one_pass_per_format() {
        let Some(gpu) = gpu() else { return };
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(v.uv, 0.0, 1.0); }";
        let keys: Vec<u64> = crate::FORMATS.iter().map(|f| cache_key_in(src, &[], *f)).collect();
        assert!(keys[0] != keys[1] && keys[1] != keys[2] && keys[0] != keys[2], "{keys:?}");
        for format in crate::FORMATS {
            let pass = gpu.cached_pass_in("cached", src, &[], format).unwrap();
            assert_eq!(pass.format(), format);
            assert!(Arc::ptr_eq(&pass, &gpu.cached_pass_in("cached", src, &[], format).unwrap()));
        }
        assert_eq!(gpu.cached_pass("cached", src, &[]).unwrap().format(), FORMAT);
        // Nothing else between nodes.
        assert!(Pass::compile_in(&gpu, "x", src, &[], wgpu::TextureFormat::Rgba8Unorm).is_err());
        assert!(Tex::new_in(&gpu, 1, 1, wgpu::TextureFormat::Rgba8Unorm, "x").is_err());
    }

    #[test]
    fn without_float_filtering_no_pass_renders_32_bit_floats() {
        let Ok(gpu) = Gpu::headless_without_float_filtering(crate::AdapterChoice::Software) else { return };
        assert!(!gpu.float_textures() && !gpu.float_targets());
        let src = "@fragment fn main(v: PnVertex) -> @location(0) vec4f { return vec4f(1.0); }";
        let e = Pass::compile_in(&gpu, "float", src, &[], FLOAT_FORMAT).err().unwrap();
        assert!(e.0.contains("cannot render into 32-bit floats"), "{e}");
        // A state file's 32-bit texture comes back as half floats.
        let bytes: Vec<u8> = (0..4).flat_map(|i| (1.5f32 + i as f32).to_le_bytes()).collect();
        let back = gpu.upload_rgba32f(1, 1, &bytes, "back").unwrap();
        assert_eq!(back.format(), FORMAT);
        assert_eq!(gpu.read(&back).unwrap().data, [[1.5, 2.5, 3.5, 4.5]]);
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn a_pass_writes_the_locations_of_its_result_struct() {
        let Some(gpu) = gpu() else { return };
        let src = "struct Out { @location(0) a: vec4f, @location(2) c: vec4f }
            @fragment fn main(v: PnVertex) -> Out { return Out(vec4f(0.25), vec4f(0.75)); }";
        let pass = Pass::compile(&gpu, "two", src, &[]).unwrap();
        assert_eq!(pass.outputs(), 3);
        assert!(pass.writes_output(0) && !pass.writes_output(1) && pass.writes_output(2));
        assert!(!pass.writes_output(99));
        let a = Tex::new(&gpu, 2, 2, "a").unwrap();
        let c = Tex::new(&gpu, 2, 2, "c").unwrap();
        let input = PassInput { inputs: &[], seconds: 0.0, frame: 0, param: &|_| None };
        pass.render_targets(&gpu, &[Some(&a), None, Some(&c)], &input, 0, 1).unwrap();
        assert_eq!(gpu.read(&a).unwrap().data[0], [0.25; 4]);
        assert_eq!(gpu.read(&c).unwrap().data[0], [0.75; 4]);
        // Targets that do not fit the locations, or differ in size, are an error, not a panic.
        let small = Tex::new(&gpu, 1, 1, "small").unwrap();
        for bad in [vec![Some(&a)], vec![Some(&a), Some(&c), Some(&c)], vec![Some(&a), None, Some(&small)]] {
            assert!(pass.render_targets(&gpu, &bad, &input, 0, 1).is_err());
        }
        assert!(pass.render(&gpu, &a, &input).is_err());
        // A shader that returns nothing, or a location past the last output.
        let none = "@fragment fn main(v: PnVertex) { }";
        assert!(Pass::compile(&gpu, "none", none, &[]).err().unwrap().0.contains("returns no picture"));
        let far = "struct Out { @location(5) a: vec4f } @fragment fn main(v: PnVertex) -> Out { return Out(vec4f(1.0)); }";
        assert!(Pass::compile(&gpu, "far", far, &[]).err().unwrap().0.contains("@location(5)"));
        assert_eq!(gpu.errors().count, 0);
    }

    #[test]
    fn the_bytes_per_pixel_of_all_targets_follow_wgpus_count() {
        assert_eq!(target_bytes(4, crate::BYTE_FORMAT), 32);
        assert_eq!(target_bytes(4, FORMAT), 32);
        assert_eq!(target_bytes(2, FLOAT_FORMAT), 32);
        assert_eq!(target_bytes(3, FLOAT_FORMAT), 48);
    }
}
