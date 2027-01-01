// The surfaces of tex.surface_mapper (crates/gpu/src/surfaces.rs). The triangles come from the CPU,
// already in place, each vertex with its point in the surface's picture. The pixels near the
// outline measure their distance to it in target pixels: for the smooth edge, the soft edge and
// the line around the grid. Premultiplied alpha throughout.

struct Surface {
    // The part of the input shown: x, y, width, height.
    part: vec4f,
    // The grid's colour, linear.
    color: vec3f,
    // Multiplies colour and alpha.
    level: f32,
    // Ems of the name per size of the surface's picture, across and down.
    em: vec2f,
    // Half the width of the name, in ems.
    half_name: f32,
    // Width of the soft edge in pixels, 0 for none.
    soft: f32,
    // The outline's points.
    first: u32,
    count: u32,
    // The name's letters.
    letter: u32,
    letters: u32,
    // Width of the grid's lines in pixels; 0 shows the input.
    line: f32,
    _p0: f32,
    _p1: f32,
    _p2: f32,
}

@group(0) @binding(0) var<storage, read> surfaces: array<Surface>;
@group(0) @binding(1) var<storage, read> points: array<vec2f>;
// Per letter: where it starts (ems from the middle of the name) and its cell of the letter sheet.
@group(0) @binding(2) var<storage, read> letters: array<vec2f>;
@group(0) @binding(3) var smp: sampler;
@group(0) @binding(4) var picture: texture_2d<f32>;
// Eight cells across and down; red is the distance to the letter's outline in texels, positive
// inside.
@group(0) @binding(5) var sheet: texture_2d<f32>;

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
fn vs(@location(0) pos: vec4f, @location(1) uv: vec2f, @location(2) index: u32) -> V {
    var v: V;
    v.pos = pos;
    v.uv = uv;
    v.index = index;
    return v;
}

// How far `p` is inside the outline (negative outside), by the even-odd rule.
fn depth(s: Surface, p: vec2f) -> f32 {
    var d2 = 1e18;
    var inside = false;
    var a = points[s.first + s.count - 1u];
    for (var k = 0u; k < s.count; k++) {
        let b = points[s.first + k];
        let e = b - a;
        let q = p - a;
        let t = clamp(dot(q, e) / max(dot(e, e), 1e-12), 0.0, 1.0);
        let r = q - e * t;
        d2 = min(d2, dot(r, r));
        if ((a.y > p.y) != (b.y > p.y)) && (p.x < a.x + (p.y - a.y) / (b.y - a.y) * (b.x - a.x)) {
            inside = !inside;
        }
        a = b;
    }
    let d = sqrt(d2);
    return select(-d, d, inside);
}

// How much of a line `width` pixels wide covers a pixel `d` pixels from its middle.
fn line(d: f32, width: f32) -> f32 {
    return clamp(width * 0.5 + 0.5 - d, 0.0, 1.0);
}

// The alignment grid at `uv`: eight cells each way with the diagonals, the outline, and the name on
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

// The surface's picture at `uv`, `d` pixels inside the outline.
fn shown(s: Surface, uv: vec2f, dx: vec2f, dy: vec2f, d: f32) -> vec4f {
    if s.line > 0.0 {
        return vec4f(grid(s, uv, dx, dy, d), 1.0);
    }
    return textureSampleLevel(picture, smp, s.part.xy + uv * s.part.zw, 0.0) * s.level;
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
    let d = depth(s, v.pos.xy);
    var a = clamp(d + 0.5, 0.0, 1.0);
    if s.soft > 0.0 {
        a *= smoothstep(0.0, s.soft, d);
    }
    if a <= 0.0 {
        discard;
    }
    return shown(s, clamp(v.uv, vec2f(0.0), vec2f(1.0)), dx, dy, d) * a;
}
