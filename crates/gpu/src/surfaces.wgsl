// The surfaces of tex.surface_mapper (crates/gpu/src/surfaces.rs). The triangles come from the CPU,
// already in place, each vertex with its point in the surface's picture. The pixels near the
// outline measure their distance to it in target pixels: for the smooth edge, the soft edge and
// the line around the grid. Premultiplied alpha throughout.

struct Surface {
    // The part of the input shown: x, y, width, height; negative sizes run back from there. Under the
    // grid all of it.
    part: vec4f,
    // The grid's colour, linear.
    color: vec3f,
    // Width of the grid's lines in pixels; 0 shows the input.
    line: f32,
    // Ems of the name per size of the picture, across and down.
    em: vec2f,
    // Half the width of the name, in ems.
    half_name: f32,
    // Width of the soft edge in pixels, 0 for none.
    soft: f32,
    // The name's letters.
    letter: u32,
    letters: u32,
    // 1 where across the surface runs down the picture.
    swap: u32,
    _p: u32,
}

// A surface's outline in squares, each with the pieces a pixel in it has to look at
// (crates/ops/src/surfaces/near.rs).
struct Near {
    // The whole one: its top left corner and its side, in pixels.
    origin: vec2f,
    side: f32,
    _p: f32,
    // Of a square that is cut: the index of its four parts, and CUT. Of another: its first piece,
    // and twice their number plus 1 where a pixel without any is inside.
    nodes: array<vec2u>,
}

const CUT: u32 = 0x80000000u;

@group(0) @binding(0) var<storage, read> surfaces: array<Surface>;
// Per letter: where it starts (ems from the middle of the name) and its cell of the letter sheet.
@group(0) @binding(1) var<storage, read> letters: array<vec2f>;
@group(0) @binding(2) var smp: sampler;
@group(0) @binding(3) var picture: texture_2d<f32>;
// Eight cells across and down; red is the distance to the letter's outline in texels, positive
// inside.
@group(0) @binding(4) var sheet: texture_2d<f32>;
@group(1) @binding(0) var<storage, read> near: Near;
// From one point to another, in pixels.
@group(1) @binding(1) var<storage, read> pieces: array<vec4f>;

// The letter sheet, as crates/ops/src/tex/surface_mapper/letters.rs draws it: cell size, texels per
// em, and where in the cell a letter starts and its capitals' middle lies.
const CELL: f32 = 64.0;
const CELLS: f32 = 8.0;
const EM: f32 = 44.0;
const ORIGIN: vec2f = vec2f(8.0, 28.0);

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
    @location(1) @interpolate(flat) index: u32,
}

@vertex
fn vs(@location(0) pos: vec4f, @location(1) uv: vec2f, @builtin(instance_index) index: u32) -> V {
    var v: V;
    v.pos = pos;
    v.uv = uv;
    v.index = index;
    return v;
}

// How far `p` is inside the outline (negative outside), by the even-odd rule. Exact as far as the
// edge reaches, and a large number beyond.
fn depth(p: vec2f) -> f32 {
    var q = (p - near.origin) / near.side;
    if any(q < vec2f(0.0)) || any(q >= vec2f(1.0)) {
        return -1e9;
    }
    var node = near.nodes[0];
    // At most twelve cuts from 65536 pixels to 16.
    for (var k = 0u; k < 16u && (node.y & CUT) != 0u; k++) {
        q *= 2.0;
        let part = vec2u(q >= vec2f(1.0));
        q -= vec2f(part);
        node = near.nodes[node.x + part.x + 2u * part.y];
    }
    var d2 = 1e18;
    var inside = (node.y & 1u) != 0u;
    let end = node.x + ((node.y & ~CUT) >> 1u);
    for (var k = node.x; k < end; k++) {
        let a = pieces[k].xy;
        let b = pieces[k].zw;
        let e = b - a;
        let q = p - a;
        let t = clamp(dot(q, e) / max(dot(e, e), 1e-12), 0.0, 1.0);
        let r = q - e * t;
        d2 = min(d2, dot(r, r));
        if ((a.y > p.y) != (b.y > p.y)) && (p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x)) {
            inside = !inside;
        }
    }
    let d = sqrt(d2);
    return select(-d, d, inside);
}

// How much of a line `width` pixels wide covers a pixel `d` pixels from its middle.
fn line(d: f32, width: f32) -> f32 {
    return clamp(width * 0.5 + 0.5 - d, 0.0, 1.0);
}

// A place on the surface, or a way across it, with the axes of the picture.
fn turned(s: Surface, v: vec2f) -> vec2f {
    return select(v, v.yx, s.swap != 0u);
}

// The alignment grid at the point `uv` of the picture: eight cells each way with the diagonals, the outline, and the name on
// a black field. `dx` and `dy` are the changes of `uv` per pixel.
fn grid(s: Surface, uv: vec2f, dx: vec2f, dy: vec2f, d: f32) -> vec3f {
    // Pixels per change of u, v, u - v and u + v.
    let per_u = 1.0 / max(length(vec2f(dx.x, dy.x)), 1e-9);
    let per_v = 1.0 / max(length(vec2f(dx.y, dy.y)), 1e-9);
    let per_a = 1.0 / max(length(vec2f(dx.x - dx.y, dy.x - dy.y)), 1e-9);
    let per_b = 1.0 / max(length(vec2f(dx.x + dx.y, dy.x + dy.y)), 1e-9);
    let f = abs(fract(uv * 8.0 + 0.5) - 0.5) / 8.0;
    var g = max(line(f.x * per_u, s.line), line(f.y * per_v, s.line));
    g = max(g, line(abs(uv.x - uv.y) * per_a, s.line));
    g = max(g, line(abs(uv.x + uv.y - 1.0) * per_b, s.line));
    var rgb = s.color * g;

    // The name: `q` in ems from its middle.
    let q = (uv - 0.5) * s.em;
    let field = max(abs(q.x) - s.half_name - 0.25, abs(q.y) - 0.65);
    if s.letters > 0u && field < 0.0 {
        rgb = vec3f(0.0);
        // Texels per pixel.
        let gx = dx * s.em * EM;
        let gy = dy * s.em * EM;
        let texels = max(sqrt(abs(gx.x * gy.y - gx.y * gy.x)), 1e-6);
        var ink = -1e9;
        for (var k = 0u; k < s.letters; k++) {
            let l = letters[s.letter + k];
            let t = vec2f(q.x - l.x, q.y) * EM + ORIGIN;
            if all(t >= vec2f(0.5)) && all(t <= vec2f(CELL - 0.5)) {
                let cell = vec2f(l.y % CELLS, floor(l.y / CELLS));
                let at = (cell * CELL + t) / (CELL * CELLS);
                ink = max(ink, textureSampleLevel(sheet, smp, at, 0.0).r);
            }
        }
        rgb = vec3f(clamp(ink / texels + 0.5, 0.0, 1.0));
    }
    return mix(rgb, s.color, clamp(s.line * 1.5 + 0.5 - d, 0.0, 1.0));
}

// What the surface shows at its point `place`, `d` pixels inside the outline.
fn shown(s: Surface, place: vec2f, dx: vec2f, dy: vec2f, d: f32) -> vec4f {
    let uv = s.part.xy + turned(s, place) * s.part.zw;
    if s.line > 0.0 {
        return vec4f(grid(s, uv, turned(s, dx) * s.part.zw, turned(s, dy) * s.part.zw, d), 1.0);
    }
    return textureSampleLevel(picture, smp, uv, 0.0);
}

// Inside, out of the edge's reach.
@fragment
fn fs_core(v: V) -> @location(0) vec4f {
    return shown(surfaces[v.index], v.uv, dpdx(v.uv), dpdy(v.uv), 1e9);
}

// Near the outline. Nothing is written where the surface is not, so the stencil stays free there.
@fragment
fn fs_edge(v: V) -> @location(0) vec4f {
    let dx = dpdx(v.uv);
    let dy = dpdy(v.uv);
    let s = surfaces[v.index];
    let d = depth(v.pos.xy);
    var a = clamp(d + 0.5, 0.0, 1.0);
    if s.soft > 0.0 {
        a *= smoothstep(0.0, s.soft, d);
    }
    if a <= 0.0 {
        discard;
    }
    return shown(s, clamp(v.uv, vec2f(0.0), vec2f(1.0)), dx, dy, d) * a;
}
