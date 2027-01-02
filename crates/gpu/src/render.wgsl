// The render node's passes (render.rs): a colour pass (material, input texture, part colours,
// texture coordinates or normals; phong materials lit by the lights, optionally with the
// resolution overlay) in two halves, the opaque pixels writing depth and the see-through ones
// drawn back to front over them; a data pass (texture coordinates, part id + 1, distance along
// the view), the measuring pass for res.analyze (the texture coordinates' derivatives per
// pixel), and per light casting shadows the shadow pass (depth only, see-through pixels left
// out) and the tint pass (what see-through surfaces let through, and the nearest one's depth).
// For ambient occlusion a prepass writes the opaque pixels' positions and normals (ao.wgsl takes
// it from there); the colour pass dims ambient and environment light by the result.
//
// Wireframes draw every triangle's corners on their own (vs_wire), with barycentric
// coordinates: a pixel's distance to the nearest edge, in pixels, gives the line's coverage in
// every pass; the faces between them show nothing, a fill colour, or nothing while hiding the
// lines behind them (drawn last: fs_hide writes the faces' depth, then fs_over, or the data and
// measuring passes' own, the lines where it is the nearest).
// A triangle thinner on screen than its lines is widened in its own plane (vs_wire), so a far
// thin prism stays a whole line instead of breaking into the pixels it happens to hit; its lines
// reach a little beyond its edges there.
// Lines through instances (geo::Lines) draw a unit quad per instance, which the vertex stage
// turns into the segment ending at that instance's point: a ribbon facing the viewer, its corners
// mitred with the neighbouring segments' (line_vertex).
// Occluders draw first and write depth; they leave the colour as it is, or, as a black cover,
// draw opaque black and write their distance in the data pass.
//
// Material programs (render/program.rs) are this module with a user's code in front and
// PN_PROGRAM true: every pass moves the model's vertices through pn_vertex, and every pass that
// asks what a surface shows (colour, shadow, tint, data, prepass) asks pn_surface, so shadows,
// cut-outs and the data output follow the program. The built-in module has PN_PROGRAM false
// and stubs for both hooks; its branches on PN_PROGRAM fold away.

// Alpha from which a pixel is opaque (render::OPAQUE).
const OPAQUE: f32 = 0.998;
// Alpha below which a surface is left out of the data pass: it lets nearly everything through.
const FAINT: f32 = 0.05;

// gpu::render::Light.
struct Light {
    // xyz: where it is; w: 0 ambient, 1 directional, 2 point, 3 spot, 4 projector,
    // 5 environment.
    position: vec4f,
    // xyz: where it shines to (unit), an environment light's turn in radians and its last mip;
    // w: cosine of half the spot's cone.
    direction: vec4f,
    // rgb: linear colour times intensity; w: cosine where the spot starts to fade.
    color: vec4f,
    // x: 1 where it fades with the square of the distance; y: its shadow map's layer + 1, 0
    // without shadows; z: its picture's slot + 1, 0 for white; w: the shadow bias's factor.
    extra: vec4f,
    // World to the light's clip space: its shadow map's, a projector's picture's.
    clip: mat4x4f,
};

struct Frame {
    clip: mat4x4f,
    view_z: vec4f,
    // w 1, or 2 where sprites turn to it: the eye's position; w 0: a parallel view, xyz the
    // direction to the viewer.
    eye: vec4f,
    mode: u32,
    light_count: u32,
    shade_all: u32,
    overlay: u32,
    // gpu::projection::Overlay: render pixels per needed projector pixel, the factor for a
    // coarser node behind the texture, and the cap where the render itself is too coarse.
    overlay_scale: vec2f,
    overlay_factor: f32,
    overlay_cap: f32,
    // x: texels across a shadow map; y: across a tint map; z: 1 where the tint maps hold
    // anything; w: 1 where ambient occlusion was drawn.
    shadow: vec4f,
    // xy: the size in pixels of what the frame draws into; z: its samples per pixel; w: 1 for a
    // light's shadow and tint passes.
    pixels: vec4f,
    lights: array<Light, 16>,
};

struct Draw {
    world: mat4x4f,
    n0: vec4f,
    n1: vec4f,
    n2: vec4f,
    color: vec4f,
    // rgb: the highlight's colour; w: its exponent.
    specular: vec4f,
    emit: vec4f,
    part: u32,
    // 0 constant, 1 phong, 2 pbr, 3 occluder, 4 occluder drawn black.
    shading: u32,
    metallic: f32,
    roughness: f32,
    // x: a wireframe's line width in pixels, 0 for a whole surface; y: 1 where the edges inside
    // flat polygons are left out; z: its faces, 0 open, 1 filled, 2 hidden.
    wire: vec4f,
    // The filled faces' colour, straight alpha.
    fill: vec4f,
    // x: 1 where drawn once per instance (geo::Instances); y: which instance textures are
    // there, bit 0 aim, 1 scale, 2 colour, bit 3 where each copy faces the camera, bit 4 where
    // the copies are the segments of lines through the instances, bits 5 to 7 tile, opacity and
    // glow, bit 8 where copies without a tile of their own take the sheet's one by one; z: the bits
    // of the f32 every copy's scale (a line's width) is multiplied by; w: the most copies drawn, so a number kept
    // on the GPU that says more draws no more.
    inst: vec4u,
    // Lines through the instances (geo::Lines): x points per line (0: one line through all),
    // y their distance in the list, z bit 0 closed lines, bit 1 a count on the GPU, bit 2 every
    // two points a line of their own (instance i joins points 2i and 2i + 1), bit 3 lines of any
    // length (each point's aim texel holds its place along its line and the line's points), w
    // the most points.
    lines: vec4u,
    // Sprites (inst.y bit 3): x 1 where a disc is cut out of the square, y how far in from the
    // outline it fades (0 a hard edge, 1 from the centre). z and w, of any draw: z 1 where it adds
    // its colour to what lies behind it (fs_add), w its opacity (geo::CopyLook).
    sprite: vec4f,
    // x: the maps the material has, one bit each: bit 0 the height map. The same bit 8 higher:
    // that map's picture was decoded from sRGB. Bit 16: the height map moves the vertices
    // (vs_moved); bits 17 and 18: the texture coordinates lie in one repeat of it, across and
    // down. Bits 1 to 5: the normal, occlusion, emission, roughness and metallic maps, each in
    // place of its number; bit 19: the normal map's green points down the picture. y: the
    // columns and, 16 bits higher, the rows of the sheet the pictures are, 0 where each is one
    // picture; z: the draw's tile (geo::CopyLook). w: free.
    maps: vec4u,
    // The height map: x how far white stands out along the normal, in the model's units; y the
    // brightness that stays on the surface where the vertices move. z: what the normal map's slopes
    // are multiplied by. w: what the light the surface gives off is multiplied by (geo::CopyLook).
    relief: vec4f,
};

const PN_HEIGHT_MAP: u32 = 1u;
const PN_NORMAL_MAP: u32 = 2u;
const PN_OCCLUSION_MAP: u32 = 4u;
const PN_EMIT_MAP: u32 = 8u;
const PN_ROUGHNESS_MAP: u32 = 16u;
const PN_METALLIC_MAP: u32 = 32u;
const PN_HEIGHT_FROM_SRGB: u32 = 256u;
const PN_MOVED: u32 = 65536u;
const PN_ONE_REPEAT_X: u32 = 131072u;
const PN_ONE_REPEAT_Y: u32 = 262144u;
const PN_NORMAL_DOWN: u32 = 524288u;

// Bits of Draw::inst.y.
const PN_COPY_TILE: u32 = 32u;
const PN_COPY_OPACITY: u32 = 64u;
const PN_COPY_GLOW: u32 = 128u;
const PN_TILE_BY_INDEX: u32 = 256u;

@group(0) @binding(0) var<uniform> frame: Frame;
@group(0) @binding(1) var samp: sampler;
@group(1) @binding(0) var<uniform> draw: Draw;
@group(2) @binding(0) var tex: texture_2d<f32>;
// Instances: texel i % width, i / width of each is instance i's (geo::Instances).
@group(2) @binding(1) var inst_position: texture_2d<f32>;
@group(2) @binding(2) var inst_aim: texture_2d<f32>;
@group(2) @binding(3) var inst_scale: texture_2d<f32>;
@group(2) @binding(4) var inst_color: texture_2d<f32>;
@group(2) @binding(13) var inst_tile: texture_2d<f32>;
@group(2) @binding(14) var inst_opacity: texture_2d<f32>;
@group(2) @binding(15) var inst_glow: texture_2d<f32>;
// The colour pass only.
@group(3) @binding(0) var shadow_maps: texture_depth_2d_array;
@group(3) @binding(1) var shadow_samp: sampler_comparison;
@group(3) @binding(2) var picture0: texture_2d<f32>;
@group(3) @binding(3) var picture1: texture_2d<f32>;
@group(3) @binding(4) var picture2: texture_2d<f32>;
@group(3) @binding(5) var picture3: texture_2d<f32>;
@group(3) @binding(6) var picture_samp: sampler;
@group(3) @binding(7) var tint_maps: texture_2d_array<f32>;
// The environment light's maps (environment.rs): prefiltered for roughness by mip, and the
// irradiance over pi.
@group(3) @binding(8) var env_specular: texture_2d<f32>;
@group(3) @binding(9) var env_irradiance: texture_2d<f32>;
@group(3) @binding(10) var env_samp: sampler;
// Ambient occlusion (ao.wgsl's blur): visibility in red, the distance along the view in green.
@group(3) @binding(11) var ao_map: texture_2d<f32>;

const PI: f32 = 3.14159265;

struct VOut {
    // Invariant: hiding faces and their lines must reach the same depth in two pipelines.
    @builtin(position) @invariant pos: vec4f,
    @location(0) world: vec3f,
    @location(1) normal: vec3f,
    @location(2) uv: vec2f,
    // Wireframes: barycentric coordinates, and in w the bits of the edges inside flat polygons
    // (bit k: the edge opposite corner k). A surface moved by its height map (never a wireframe):
    // in xyz the surface its relief lies on, which is where the point was in the world before it
    // moved, except at hard edges; w is above 0 there (vs_moved).
    @location(3) edge: vec4f,
    // An instance's colour, multiplying the surface's, and its opacity in w; white and 1 without
    // instances.
    @location(4) tint: vec4f,
    // Where the surface goes in the world when it rises by one unit of the model along its
    // normal. Not the normal: that one leans the other way under an uneven scale.
    @location(5) rise: vec3f,
    // Where the point is in the model's own space, for a normal map: its slopes are the model's.
    // Of a surface moved by its height map, where it was before, as in `edge`.
    @location(6) own: vec3f,
    // What an instance multiplies the surface's own light by.
    @location(7) glow: f32,
    // The tile of a sheet the surface's pictures show.
    @location(8) @interpolate(flat) tile: u32,
};

@vertex
fn vs(
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) uv: vec2f,
    @builtin(instance_index) i: u32,
) -> VOut {
    return place(p, n, uv, i);
}

// Instance i's texel of t; `fallback` past the texture's end.
fn instance_texel(t: texture_2d<f32>, i: u32, fallback: vec4f) -> vec4f {
    let size = textureDimensions(t);
    let at = vec2u(i % max(size.x, 1u), i / max(size.x, 1u));
    if at.y >= size.y {
        return fallback;
    }
    return textureLoad(t, at, 0);
}

// The tile of the material's sheet that instance i shows; 0 without a sheet. `nth`: its number
// where the copies take the tiles one after the other.
fn pn_copy_tile(i: u32, nth: u32) -> u32 {
    if draw.maps.y == 0u {
        return 0u;
    }
    let tiles = (draw.maps.y & 0xffffu) * (draw.maps.y >> 16u);
    var tile = draw.maps.z;
    if (draw.inst.y & PN_COPY_TILE) != 0u {
        // The whole part counts, with a little slack for numbers a hair below a whole one. Past the
        // last tile it starts over, below 0 too.
        let n = f32(tiles);
        let t = floor(instance_texel(inst_tile, i, vec4f(0.0)).x + 1e-3);
        tile += u32(clamp(t - n * floor(t / n), 0.0, n - 1.0));
    } else if (draw.inst.y & PN_TILE_BY_INDEX) != 0u {
        tile += nth % tiles;
    }
    return tile % tiles;
}

// Instance i's opacity.
fn pn_copy_opacity(i: u32) -> f32 {
    if (draw.inst.y & PN_COPY_OPACITY) == 0u {
        return 1.0;
    }
    return clamp(instance_texel(inst_opacity, i, vec4f(1.0)).x, 0.0, 1.0);
}

// What instance i multiplies the light the surface gives off by.
fn pn_copy_glow(i: u32) -> f32 {
    if (draw.inst.y & PN_COPY_GLOW) == 0u {
        return 1.0;
    }
    return clamp(instance_texel(inst_glow, i, vec4f(1.0)).x, 0.0, 1e4);
}

// The turn that stands a sprite square to the view: columns right, forward (away from the
// viewer) and up, as the picture has them. The forward is the view's own, the same for every
// sprite, so a disc stays round and a square keeps its sides along the picture's. Where several
// pictures with different planes are seen from one place (frame.eye.w 2), the sprite at `centre`
// turns to that place instead, the same in all of them.
fn sprite_turn(centre: vec3f) -> mat3x3f {
    if frame.eye.w > 1.5 {
        return aim_turn(centre - frame.eye.xyz);
    }
    let f = frame.view_z.xyz;
    let length_f = length(f);
    if !(length_f > 1e-12) || !(length_f < 1e30) {
        return aim_turn(vec3f(0.0, 1.0, 0.0));
    }
    let forward = f / length_f;
    // The picture's up: the clip space's y row, without its part along the view (a lens
    // shift's).
    let row_y = vec3f(frame.clip[0].y, frame.clip[1].y, frame.clip[2].y);
    let up = row_y - dot(row_y, forward) * forward;
    if !(dot(up, up) > 1e-24) {
        return aim_turn(forward);
    }
    let u = normalize(up);
    return mat3x3f(cross(forward, u), forward, u);
}

// A turn taking +y to `aim` with +z kept up as far as it can be: columns right, forward, up.
fn aim_turn(aim: vec3f) -> mat3x3f {
    let len = length(aim);
    if !(len > 1e-12) || !(len < 1e30) {
        return mat3x3f(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), vec3f(0.0, 0.0, 1.0));
    }
    let f = aim / len;
    var r = cross(f, vec3f(0.0, 0.0, 1.0));
    if dot(r, r) < 1e-12 {
        r = vec3f(1.0, 0.0, 0.0);
    }
    r = normalize(r);
    return mat3x3f(r, f, cross(r, f));
}

// Lines through the instances (geo::Lines). Instance i is the segment from the point before i
// on its line to point i; the model is a unit quad, x 0 at the segment's start and 1 at its end,
// z -0.5 and 0.5 its two sides.
const NO_POINT: u32 = 0xffffffffu;
// How far out a mitred corner may reach, in half widths (geo::MITRE_LIMIT).
const MITRE_LIMIT: f32 = 4.0;

// Whether the lines are of any length, each point saying where it lies on its own (geo::Lines
// runs).
fn line_runs() -> bool {
    return (draw.lines.z & 8u) != 0u;
}

// Point i's place along its line and its line's points, for lines of any length: kept inside
// the list whatever the texel holds.
fn line_run(i: u32) -> vec2u {
    let r = instance_texel(inst_aim, i, vec4f(0.0));
    let along = min(u32(clamp(r.x, 0.0, 16777216.0)), i);
    let points = max(u32(clamp(r.y, 0.0, 16777216.0)), along + 1u);
    return vec2u(along, points);
}

// Point i's number along its line.
fn line_along(i: u32) -> u32 {
    if line_runs() {
        return line_run(i).x;
    }
    let k = i / max(draw.lines.y, 1u);
    if draw.lines.x == 0u {
        return k;
    }
    return k % draw.lines.x;
}

// The points on point i's line (0: one line through all).
fn line_points(i: u32) -> u32 {
    if line_runs() {
        return line_run(i).y;
    }
    return draw.lines.x;
}

fn line_closed(points: u32) -> bool {
    return (draw.lines.z & 1u) != 0u && points > 2u;
}

// Whether point j is one of the points: below the most, and alive where the count is on the GPU
// (texels past it are transparent).
fn line_exists(j: u32) -> bool {
    if j >= draw.lines.w {
        return false;
    }
    if (draw.lines.z & 2u) != 0u {
        return instance_texel(inst_position, j, vec4f(0.0)).w > 0.0;
    }
    return true;
}

// The point before i on its line: a closed line's first point follows its last.
fn line_before(i: u32) -> u32 {
    let stride = max(draw.lines.y, 1u);
    let points = line_points(i);
    if line_along(i) > 0u {
        return i - stride;
    }
    if line_closed(points) {
        let j = i + (points - 1u) * stride;
        if line_exists(j) {
            return j;
        }
    }
    return NO_POINT;
}

// The point after i on its line, if there is one.
fn line_after(i: u32) -> u32 {
    let stride = max(draw.lines.y, 1u);
    let points = line_points(i);
    let along = line_along(i);
    var j = NO_POINT;
    if points == 0u || along + 1u < points {
        if i <= NO_POINT - 1u - stride {
            j = i + stride;
        }
    } else if line_closed(points) && along >= points - 1u {
        j = i - (points - 1u) * stride;
    }
    if j == NO_POINT || !line_exists(j) {
        return NO_POINT;
    }
    return j;
}

fn line_point(j: u32) -> vec3f {
    return (draw.world * vec4f(instance_texel(inst_position, j, vec4f(0.0)).xyz, 1.0)).xyz;
}

// The direction from p to the viewer (the light in a shadow pass).
fn line_to_viewer(p: vec3f) -> vec3f {
    var d = frame.eye.xyz;
    if frame.eye.w > 0.5 {
        d = frame.eye.xyz - p;
    }
    let len = length(d);
    if !(len > 1e-12) || !(len < 1e30) {
        return vec3f(0.0, 0.0, 1.0);
    }
    return d / len;
}

// The side of a ribbon along `t` seen along `v`: unit, square to both; zero where t is along v.
fn line_side(t: vec3f, v: vec3f) -> vec3f {
    let s = cross(t, v);
    let len = length(s);
    if !(len > 1e-9 * max(length(t), 1e-30)) {
        return vec3f(0.0);
    }
    return s / len;
}

// A corner of segment i's ribbon: at its start (p.x 0) or end, on side p.z (-0.5 or 0.5). Every
// segment of a joint works its corners out from the same three points, so they meet.
fn line_vertex(p: vec3f, i: u32) -> VOut {
    var o: VOut;
    o.edge = vec4f(1.0, 1.0, 1.0, 0.0);
    o.uv = vec2f(p.x, p.z + 0.5);
    o.tint = vec4f(1.0);
    o.glow = 1.0;
    o.world = vec3f(0.0);
    o.normal = vec3f(0.0, 0.0, 1.0);
    // Outside the picture: nothing is drawn of a segment that is none.
    o.pos = vec4f(-2.0, -2.0, 0.5, 1.0);
    let pairs = (draw.lines.z & 4u) != 0u;
    var before = NO_POINT;
    var last = i;
    if pairs {
        if i < 0x7fffffffu {
            before = 2u * i;
            last = 2u * i + 1u;
        }
    } else {
        before = line_before(i);
    }
    if before == NO_POINT {
        return o;
    }
    // A segment shows one tile, that of the point it starts at.
    o.tile = pn_copy_tile(before, select(before, i, pairs));
    let a = line_point(before);
    let b = line_point(last);
    let d = b - a;
    if !(dot(d, d) > 1e-20) {
        return o;
    }
    let end = p.x > 0.5;
    let here = select(before, last, end);
    let at = select(a, b, end);
    let v = line_to_viewer(at);
    let s = line_side(d, v);
    if dot(s, s) == 0.0 {
        return o;
    }
    // The neighbouring segment at this end, where the line goes on; a pair has none.
    var other = NO_POINT;
    if pairs {
        other = NO_POINT;
    } else if end {
        other = line_after(i);
    } else {
        other = line_before(before);
        if other == i {
            other = NO_POINT;
        }
    }
    var side = s;
    if other != NO_POINT {
        let q = line_point(other);
        let s2 = line_side(select(a - q, q - b, end), v);
        let m = s + s2;
        if dot(s2, s2) > 0.0 && dot(m, m) > 1e-6 {
            let mn = normalize(m);
            side = mn / max(dot(mn, s), 1.0 / MITRE_LIMIT);
        }
    }
    let has = draw.inst.y;
    var w = 0.5 * abs(bitcast<f32>(draw.inst.z));
    if (has & 2u) != 0u {
        w *= abs(instance_texel(inst_scale, here, vec4f(1.0)).x);
    }
    if (has & 4u) != 0u {
        o.tint = vec4f(max(instance_texel(inst_color, here, vec4f(1.0)).rgb, vec3f(0.0)), 1.0);
    }
    o.tint.w = pn_copy_opacity(here);
    o.glow = pn_copy_glow(here);
    var world = at + side * (2.0 * p.z * w);
    // From a light the ribbon stands back along the light by its half width, so the ribbon the
    // camera sees is not in its own shadow.
    if frame.pixels.w > 0.5 {
        world -= v * w;
    }
    o.world = world;
    o.own = world;
    o.pos = frame.clip * vec4f(world, 1.0);
    o.normal = v;
    o.rise = v;
    return o;
}

fn place(p_model: vec3f, n_model: vec3f, uv_model: vec2f, i: u32) -> VOut {
    if draw.inst.x == 1u && i >= draw.inst.w {
        // A copy past the most: outside the depth range, so nothing of it is drawn.
        var none: VOut;
        none.pos = vec4f(0.0, 0.0, 2.0, 1.0);
        return none;
    }
    // A program's vertex hook moves the model's own vertex, before any copy is placed.
    var p = p_model;
    var n = n_model;
    var uv = uv_model;
    if PN_PROGRAM {
        let moved = pn_vertex(PnModelVertex(p_model, n_model, uv_model, i));
        p = moved.position;
        n = moved.normal;
        uv = moved.uv;
    }
    var model = p;
    var normal = n;
    let n_length = length(n);
    var rise = select(vec3f(0.0), n / n_length, n_length > 1e-12);
    var tint = vec4f(1.0);
    var glow = 1.0;
    let tile = pn_copy_tile(i, i);
    if draw.inst.x == 1u {
        let has = draw.inst.y;
        if (has & 16u) != 0u {
            return line_vertex(p_model, i);
        }
        var turn = mat3x3f(vec3f(1.0, 0.0, 0.0), vec3f(0.0, 1.0, 0.0), vec3f(0.0, 0.0, 1.0));
        var scale = vec3f(1.0);
        if (has & 1u) != 0u {
            turn = aim_turn(instance_texel(inst_aim, i, vec4f(0.0)).xyz);
        }
        if (has & 2u) != 0u {
            scale = instance_texel(inst_scale, i, vec4f(1.0)).xyz;
        }
        if (has & 4u) != 0u {
            tint = vec4f(max(instance_texel(inst_color, i, vec4f(1.0)).rgb, vec3f(0.0)), 1.0);
        }
        tint.w = pn_copy_opacity(i);
        glow = pn_copy_glow(i);
        scale *= bitcast<f32>(draw.inst.z);
        let at = instance_texel(inst_position, i, vec4f(0.0)).xyz;
        if (has & 8u) != 0u {
            // A sprite: square to the view, its front (-y) to the viewer, its +z along the
            // picture's up, its size in the world's units, whatever the item's placement does
            // to its position. From a light it stands square to the light, so it throws the
            // shadow of a disc whatever the camera, and stands back along the light by its
            // reach (the corners of the unit square, 0.71 of its size, whether or not a disc is
            // cut out of it), so the sprite the camera sees is never in its own shadow.
            let centre = (draw.world * vec4f(at, 1.0)).xyz;
            let facing = sprite_turn(centre);
            var back = vec3f(0.0);
            if frame.pixels.w > 0.5 {
                back = facing[1] * 0.7072 * max(max(abs(scale.x), abs(scale.y)), abs(scale.z));
            }
            let inverse = select(vec3f(0.0), 1.0 / scale, abs(scale) > vec3f(1e-12));
            var o: VOut;
            o.world = centre + back + facing * (p * scale);
            o.pos = frame.clip * vec4f(o.world, 1.0);
            o.normal = facing * (n * inverse);
            o.rise = facing * (rise * scale);
            o.uv = uv;
            o.edge = vec4f(1.0, 1.0, 1.0, 0.0);
            o.own = p;
            o.tint = tint;
            o.glow = glow;
            o.tile = tile;
            return o;
        }
        model = turn * (p * scale) + at;
        // A flat scale squashes the normal to zero; the fragment stages then face the viewer.
        let inverse = select(vec3f(0.0), 1.0 / scale, abs(scale) > vec3f(1e-12));
        normal = turn * (n * inverse);
        rise = turn * (rise * scale);
    }
    let w = draw.world * vec4f(model, 1.0);
    var o: VOut;
    o.pos = frame.clip * w;
    o.world = w.xyz;
    o.normal = mat3x3f(draw.n0.xyz, draw.n1.xyz, draw.n2.xyz) * normal;
    o.rise = (draw.world * vec4f(rise, 0.0)).xyz;
    o.uv = uv;
    o.edge = vec4f(1.0, 1.0, 1.0, 0.0);
    o.own = p;
    o.tint = tint;
    o.glow = glow;
    o.tile = tile;
    return o;
}

@vertex
fn vs_wire(
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) uv: vec2f,
    @location(3) edge: vec4f,
    @location(4) next: vec3f,
    @location(5) previous: vec3f,
    @builtin(instance_index) i: u32,
) -> VOut {
    var o = place(p, n, uv, i);
    o.edge = edge;
    // Filled faces would show their fill beyond their edges: they keep their size.
    if draw.wire.x <= 0.0 || faces() == 1u {
        return o;
    }
    let a = o.world;
    let b = place(next, n, uv, i).world;
    let c = place(previous, n, uv, i).world;
    let ca = frame.clip * vec4f(a, 1.0);
    let cb = frame.clip * vec4f(b, 1.0);
    let cc = frame.clip * vec4f(c, 1.0);
    // Only triangles wholly in front of the eye.
    if min(ca.w, min(cb.w, cc.w)) <= 1e-6 {
        return o;
    }
    let half = 0.5 * frame.pixels.xy;
    let sa = ca.xy / ca.w * half;
    let sb = cb.xy / cb.w * half;
    let sc = cc.xy / cc.w * half;
    let area = abs((sb.x - sa.x) * (sc.y - sa.y) - (sb.y - sa.y) * (sc.x - sa.x));
    let longest = max(length(sb - sa), max(length(sc - sb), length(sa - sc)));
    // The triangle's thickness on screen: its smallest height in pixels.
    let thick = area / max(longest, 1e-6);
    let grow = 1.0 - smoothstep(2.0, 4.0, thick);
    let normal = cross(b - a, c - a);
    if grow <= 0.0 || dot(normal, normal) < 1e-24 {
        return o;
    }
    // Which corner this is: the barycentric coordinate that is 1.
    let k = select(select(2u, 1u, edge.y > 0.5), 0u, edge.x > 0.5);
    let k1 = (k + 1u) % 3u;
    let k2 = (k + 2u) % 3u;
    // A sliver's short edges (the ends of a thin prism) would draw a blot across its line: they
    // get none and do not widen it. Bits 3 to 5 of `edge.w`, by the corner opposite, as the
    // edges inside flat polygons; every corner of the triangle finds the same.
    let sliver = longest > 4.0;
    let short_ab = sliver && length(sb - sa) < 2.0;
    let short_ac = sliver && length(sc - sa) < 2.0;
    let short_bc = sliver && length(sc - sb) < 2.0;
    let short = select(0u, 1u << k2, short_ab) | select(0u, 1u << k1, short_ac) | select(0u, 1u << k, short_bc);
    let inside = u32(edge.w + 0.5) & 7u;
    let skip_inner = draw.wire.y > 0.5;
    // Half of a thin quad: a corner between a short edge and one inside the polygon, with a line
    // opposite. The quad's other long side runs through that corner, parallel to the line, and
    // belongs to the other half; both halves draw both sides (bits 6 and 7: the corner + 1), or
    // each side would end at the diagonal, which crosses the whole width of a thin quad.
    let off = select(0u, inside, skip_inner) | short;
    var quad = 0u;
    for (var j = 0u; j < 3u; j++) {
        let e1 = 1u << ((j + 1u) % 3u);
        let e2 = 1u << ((j + 2u) % 3u);
        let corner = ((short & e1) != 0u && (inside & e2) != 0u) || ((inside & e1) != 0u && (short & e2) != 0u);
        if quad == 0u && skip_inner && corner && (off & (1u << j)) == 0u {
            quad = j + 1u;
        }
    }
    o.edge.w = f32(inside | (short << 3u) | (quad << 6u));
    // Outward normals in the triangle's plane of the two edges through this corner: a to b lies
    // opposite c (corner k + 2), a to c opposite b (corner k + 1).
    var push = vec3f(0.0);
    var m1 = normalize(cross(b - a, normal));
    if dot(m1, c - a) > 0.0 {
        m1 = -m1;
    }
    var m2 = normalize(cross(c - a, normal));
    if dot(m2, b - a) > 0.0 {
        m2 = -m2;
    }
    let use1 = !short_ab && !(skip_inner && (inside & (1u << k2)) != 0u);
    let use2 = !short_ac && !(skip_inner && (inside & (1u << k1)) != 0u);
    if use1 && use2 {
        // The mitre: both edges move out by one step; at a sharp corner it is capped at one step
        // along the middle.
        let m = m1 + m2;
        let fold = 1.0 + dot(m1, m2);
        if fold > 0.5 {
            push = m / fold;
        } else if dot(m, m) > 1e-12 {
            push = normalize(m);
        } else {
            push = m1;
        }
    } else if use1 {
        push = m1;
    } else if use2 {
        push = m2;
    } else if quad == k + 1u {
        // The thin quad's corner: it moves away from the line opposite, as far as the quad's
        // other half moves it across its own line. Both halves then meet along the same moved
        // diagonal; left in place, the corner would pull this half's diagonal in and open a hole
        // down the middle of the line.
        var m3 = normalize(cross(c - b, normal));
        if dot(m3, a - b) > 0.0 {
            m3 = -m3;
        }
        push = -m3;
    } else {
        return o;
    }
    // A pixel's size in the world at this corner, along the screen's height: the clip matrix's
    // y row is the camera's up times the projection's scale.
    let up = length(vec3f(frame.clip[0][1], frame.clip[1][1], frame.clip[2][1]));
    let scale = 2.0 * ca.w / max(up * frame.pixels.y, 1e-6);
    let reach = (0.5 * max(draw.wire.x, 1.2) + 1.0) * grow;
    let moved = a + push * (reach * scale);
    // The moved corner's barycentric coordinates in the original triangle, so the lines keep
    // their place and width.
    let total = dot(normal, normal);
    let la = dot(cross(b - moved, c - moved), normal) / total;
    let lb = dot(cross(c - moved, a - moved), normal) / total;
    let lc = 1.0 - la - lb;
    var bary = vec3f(la, lb, lc);
    if k == 1u {
        bary = vec3f(lc, la, lb);
    } else if k == 2u {
        bary = vec3f(lb, lc, la);
    }
    let w = vec4f(moved, 1.0);
    o.pos = frame.clip * w;
    o.world = moved;
    o.edge = vec4f(bary, o.edge.w);
    return o;
}

// The surface's texture at the fragment, times its instance's colour. Uses derivatives: call in
// uniform control flow.
fn texel(v: VOut) -> vec4f {
    // A sheet is the material's picture; the render's input texture is none.
    if draw.maps.y != 0u && frame.mode == 0u {
        let s = pn_in_tile(v.tile, v.uv, dpdx(v.uv), dpdy(v.uv), vec2f(textureDimensions(tex)));
        return textureSampleGrad(tex, samp, s.uv, s.dx, s.dy) * vec4f(v.tint.rgb, 1.0);
    }
    return textureSample(tex, samp, v.uv) * vec4f(v.tint.rgb, 1.0);
}

// The columns and rows of the material's sheet; 1 by 1 without one.
fn pn_grid() -> vec2f {
    return vec2f(max(vec2u(draw.maps.y & 0xffffu, draw.maps.y >> 16u), vec2u(1u)));
}

// The coarsest mip level that still tells a sheet's tiles apart; `tile`: a tile's size in texels.
fn pn_last_level(tile: vec2f) -> f32 {
    return max(floor(log2(max(min(tile.x, tile.y), 1.0))) - 1.0, 0.0);
}

// Where place `own` (0 to 1) of tile `tile` lies in a sheet of `size` texels, kept so far from the
// tile's border that no texel of `level` that holds something of a neighbour is touched. `margin`:
// how much farther, in tiles.
fn pn_tile_uv(tile: u32, own: vec2f, size: vec2f, level: f32, margin: vec2f) -> vec2f {
    let grid = pn_grid();
    let columns = u32(grid.x);
    let cell = vec2f(vec2u(tile % columns, tile / columns));
    let texels = max(floor(size / exp2(level)), vec2f(1.0));
    let low = cell / grid * texels;
    let high = (cell + 1.0) / grid * texels;
    // A border inside a texel mixes both tiles in it.
    let first = ceil(low - 1e-3) + 0.5 + margin * (high - low);
    let last = floor(high + 1e-3) - 0.5 - margin * (high - low);
    let at = select(clamp(mix(low, high, own), first, last), 0.5 * (low + high), last < first);
    return at / texels;
}

// Where and how far apart a picture is sampled.
struct PnSpot {
    uv: vec2f,
    dx: vec2f,
    dy: vec2f,
};

// The spot of texture coordinates `uv` (`dx` and `dy` their change per pixel) in tile `tile` of a
// picture of `size` texels; without a sheet as they are. Every tile repeats on its own, and nothing
// of its neighbours shows at its border, however small or slanted it is.
fn pn_in_tile(tile: u32, uv: vec2f, dx: vec2f, dy: vec2f, size: vec2f) -> PnSpot {
    if draw.maps.y == 0u {
        return PnSpot(uv, dx, dy);
    }
    let grid = pn_grid();
    // A smoothed edge takes its colour up to a pixel outside the surface: that belongs to the border
    // it lies at, not to the opposite one.
    let pixel = abs(dx) + abs(dy);
    let corner = select(floor(uv), vec2f(0.0), (uv > -pixel) & (uv < 1.0 + pixel));
    // A pixel takes at most a quarter of the tile each way: smaller on screen than four pixels, a
    // tile has no more to show.
    let x = dx * min(0.25 / max(max(abs(dx.x), abs(dx.y)), 1e-9), 1.0);
    let y = dy * min(0.25 / max(max(abs(dy.x), abs(dy.y)), 1e-9), 1.0);
    // The sampler takes its level from the short side of a pixel's footprint and several texels along
    // the long one, at most 16 times as long. How far those reach out differs between graphics
    // cards, and some take up to a level more on a slant: a whole footprint and twice the short side
    // are enough for all.
    let a = length(x * size / grid);
    let b = length(y * size / grid);
    let long = max(max(a, b), 1e-9);
    let short = min(2.0 * max(min(a, b), long / 16.0), long);
    let coarsest = pn_last_level(size / grid);
    let shrink = min(exp2(coarsest) / short, 1.0);
    let level = ceil(clamp(log2(short), 0.0, coarsest));
    let margin = max(abs(x), abs(y)) * shrink * (1.0 - max(min(a, b), long / 16.0) / long);
    let at = pn_tile_uv(tile, uv - corner, size, level, margin);
    return PnSpot(at, x / grid * shrink, y / grid * shrink);
}

// The opacity of the copy a fragment belongs to. Of the material's surface only: parts, texture
// coordinates and normals show whole.
fn pn_opacity(v: VOut) -> f32 {
    if frame.mode > 1u {
        return 1.0;
    }
    if (draw.inst.y & PN_COPY_OPACITY) == 0u {
        return draw.sprite.w;
    }
    return draw.sprite.w * clamp(v.tint.w, 0.0, 1.0);
}

// What the copy a fragment belongs to multiplies the light the surface gives off by.
fn pn_glow(v: VOut) -> f32 {
    if (draw.inst.y & PN_COPY_GLOW) == 0u {
        return draw.relief.w;
    }
    return draw.relief.w * max(v.glow, 0.0);
}

// The light `emit` times `glow`, within what a half float holds.
fn pn_glowing(emit: vec3f, glow: f32) -> vec3f {
    return select(min(emit * glow, vec3f(1e4)), emit, glow == 1.0);
}

// How much of the pixel a wireframe's lines cover, as opacity (a thin line's fade included),
// times what a sprite's cut leaves; 1 on a whole surface. Uses derivatives: call in uniform
// control flow.
fn lines(v: VOut) -> f32 {
    return reach(v) * select(1.0, line_fade(), draw.wire.x > 0.0) * sprite_alpha(v);
}

// How much of the pixel a wireframe's lines cover, without a thin line's fade; 1 on a whole
// surface. Uses derivatives: call in uniform control flow.
fn reach(v: VOut) -> f32 {
    let b = v.edge.xyz;
    let gx = dpdx(b);
    let gy = dpdy(b);
    if draw.wire.x <= 0.0 {
        return 1.0;
    }
    let across = sqrt(gx * gx + gy * gy);
    let near = nearest(b, across, edges_off(v), quad_corner(v));
    return clamp(0.5 * line_width() + 0.5 - near, 0.0, 1.0);
}

// Thinner than 1.2 pixels a line would break up: it keeps that width and fades instead.
fn line_width() -> f32 {
    return max(draw.wire.x, 1.2);
}

fn line_fade() -> f32 {
    return min(draw.wire.x / 1.2, 1.0);
}

// The edges that get no line: bits 0 to 2 by the corner opposite.
fn edges_off(v: VOut) -> u32 {
    let bits = u32(v.edge.w + 0.5) & 63u;
    // Bits 3 to 5: a widened sliver's short edges, which never get a line.
    var off = bits >> 3u;
    if draw.wire.y > 0.5 {
        off |= bits;
    }
    return off & 7u;
}

// The corner + 1 through which a thin quad's other long side runs (vs_wire), 0 for none.
fn quad_corner(v: VOut) -> u32 {
    return (u32(v.edge.w + 0.5) >> 6u) & 3u;
}

// Pixels from barycentric coordinates `b` to the nearest line, `across` the coordinates' change
// per pixel, `quad` as quad_corner. Beyond an edge (only a widened thin triangle has fragments
// there) a line reaches half as far as inside, so a thin prism's line is about as wide as a near
// one's.
fn nearest(b: vec3f, across: vec3f, off: u32, quad: u32) -> f32 {
    var d = b / max(across, vec3f(1e-9));
    d = select(d, vec3f(1e9), (vec3u(off) & vec3u(1u, 2u, 4u)) != vec3u(0u));
    let out = select(abs(d), 2.0 * abs(d), d < vec3f(0.0));
    var near = min(out.x, min(out.y, out.z));
    if quad > 0u {
        // The quad's other side: where this corner's coordinate is 1; beyond it lies outside.
        let j = quad - 1u;
        let e = (1.0 - b[j]) / max(across[j], 1e-9);
        near = min(near, select(e, -2.0 * e, e < 0.0));
    }
    return near;
}

// The four samples of a pixel with four, from its centre (the standard pattern).
const SAMPLES = array<vec2f, 4>(
    vec2f(-0.125, -0.375),
    vec2f(0.375, -0.125),
    vec2f(-0.375, 0.125),
    vec2f(0.125, 0.375),
);

// What the colour pass draws of a wireframe's lines at a fragment: `alpha` their opacity there,
// `mask` the samples they cover.
struct Cover {
    alpha: f32,
    mask: u32,
};

// What the colour pass draws at a fragment: a wireframe's lines, and a sprite's cut. Uses
// derivatives: call in uniform control flow.
fn coverage(v: VOut) -> Cover {
    let line = line_cover(v);
    let sprite = sprite_cover(v);
    return Cover(line.alpha * sprite.alpha, line.mask & sprite.mask);
}

// Whether this draw's copies are sprites (geo::Instances::face_camera).
fn is_sprite() -> bool {
    return draw.inst.x == 1u && (draw.inst.y & 8u) != 0u && (draw.inst.y & 16u) == 0u;
}

// Whether this draw adds its colour to what lies behind it.
fn adds() -> bool {
    return draw.sprite.z > 0.5;
}

// How far `uv` lies from a sprite's centre: 0 there, 1 on its outline, the disc's circle or the
// square's sides.
fn sprite_radius(uv: vec2f) -> f32 {
    let d = abs(uv - vec2f(0.5)) * 2.0;
    return select(max(d.x, d.y), length(d), draw.sprite.x > 0.5);
}

// A sprite's opacity at `r` (sprite_radius): 0 outside its outline, 1 inside; a soft one fades
// smoothly from 1 - softness to the outline.
fn sprite_fade(r: f32) -> f32 {
    let soft = clamp(draw.sprite.y, 0.0, 1.0);
    if soft <= 0.0 {
        return select(0.0, 1.0, r <= 1.0);
    }
    return 1.0 - smoothstep(1.0 - soft, 1.0, r);
}

// What a sprite leaves of its square at a fragment, as opacity; 1 for anything else. For the
// passes that test no samples of their own (shadow, tint, data, measuring, prepass).
fn sprite_alpha(v: VOut) -> f32 {
    if !is_sprite() {
        return 1.0;
    }
    return sprite_fade(sprite_radius(v.uv));
}

// A sprite's cut in the colour pass. With four samples per pixel each sample is tested against a
// disc's circle on its own, so its edge is smooth; the soft fade goes into alpha. With one sample
// the pixel's centre decides. Uses derivatives: call in uniform control flow.
fn sprite_cover(v: VOut) -> Cover {
    let gx = dpdx(v.uv);
    let gy = dpdy(v.uv);
    if !is_sprite() {
        return Cover(1.0, 0xffffffffu);
    }
    let fade = sprite_fade(sprite_radius(v.uv));
    let soft = clamp(draw.sprite.y, 0.0, 1.0);
    if draw.sprite.x < 0.5 || frame.pixels.z < 3.5 {
        return Cover(fade, 0xffffffffu);
    }
    var mask = 0u;
    for (var i = 0u; i < 4u; i++) {
        let o = SAMPLES[i];
        if sprite_radius(v.uv + gx * o.x + gy * o.y) <= 1.0 {
            mask |= 1u << i;
        }
    }
    // A hard disc is whole in every sample it covers; a soft one fades at the pixel's centre.
    let alpha = select(1.0, fade, soft > 0.0);
    return Cover(select(0.0, alpha, mask != 0u), mask);
}

// A wireframe's lines. With four samples per pixel each sample is tested against the lines on
// its own. Where lines overlap, as the faces of a thin prism do along their shared edges, a
// sample is drawn once instead of their soft edges piling up; nearer lines hide farther ones
// sample by sample, and the pixel's four samples give the line its soft edge. With one sample, or
// over filled faces that cover every sample anyway, the coverage at the pixel's centre goes into
// alpha. Uses derivatives: call in uniform control flow.
fn line_cover(v: VOut) -> Cover {
    let b = v.edge.xyz;
    let gx = dpdx(b);
    let gy = dpdy(b);
    if draw.wire.x <= 0.0 {
        return Cover(1.0, 0xffffffffu);
    }
    let across = sqrt(gx * gx + gy * gy);
    let off = edges_off(v);
    let quad = quad_corner(v);
    if frame.pixels.z < 3.5 || faces() == 1u {
        let near = nearest(b, across, off, quad);
        return Cover(clamp(0.5 * line_width() + 0.5 - near, 0.0, 1.0) * line_fade(), 0xffffffffu);
    }
    let half = 0.5 * line_width();
    var mask = 0u;
    for (var i = 0u; i < 4u; i++) {
        let o = SAMPLES[i];
        if nearest(b + gx * o.x + gy * o.y, across, off, quad) <= half {
            mask |= 1u << i;
        }
    }
    return Cover(select(0.0, line_fade(), mask != 0u), mask);
}

// A distinct colour per part id: hues a golden angle apart.
fn palette(id: u32) -> vec3f {
    let h = fract(f32(id) * 0.6180339887 + 0.08);
    let k = vec3f(5.0, 3.0, 1.0);
    let p = abs(fract(vec3f(h) + k / 6.0) * 6.0 - 3.0);
    let rgb = mix(vec3f(1.0), clamp(p - 1.0, vec3f(0.0), vec3f(1.0)), 0.7) * 0.85;
    // To linear light, as every texture.
    return pow(rgb, vec3f(2.2));
}

// Texels of the bound texture per needed projector pixel along its worse axis.
fn density(uv: vec2f) -> f32 {
    return pn_density(uv * vec2f(textureDimensions(tex)), frame.overlay_scale, frame.overlay_factor, frame.overlay_cap);
}

// The fragment's position's change to the next pixel across and down, for the projector
// pictures' mip level. Set by shade(), in uniform control flow; the lights' loop that samples the
// pictures is not.
var<private> world_dx: vec3f;
var<private> world_dy: vec3f;
// The same of the surface a height map's relief is measured on; the position's own where nothing
// moves it. Set by measure().
var<private> flat_dx: vec3f;
var<private> flat_dy: vec3f;
// The normal of the surface itself, facing the viewer, where the lights get that of a height
// map's relief: shadows and the horizon are the surface's, as the shadow maps hold it. The lights'
// own normal otherwise.
var<private> pn_own_normal: vec3f;

// Where `light`'s picture lands at `p`: 0..1 from the top left, and the picture's clip w (not
// in front of the projector where it is not above zero).
fn picture_uv(light: Light, p: vec3f) -> vec3f {
    let c = light.clip * vec4f(p, 1.0);
    return vec3f(c.xy / c.w * vec2f(0.5, -0.5) + 0.5, c.w);
}

// A projector's picture at `uv` (0..1 from the top left), its change to the next pixel across
// `dx` and down `dy` choosing the mip; white without one.
fn picture(slot: u32, uv: vec2f, dx: vec2f, dy: vec2f) -> vec3f {
    switch slot {
        case 1u: { return textureSampleGrad(picture0, picture_samp, uv, dx, dy).rgb; }
        case 2u: { return textureSampleGrad(picture1, picture_samp, uv, dx, dy).rgb; }
        case 3u: { return textureSampleGrad(picture2, picture_samp, uv, dx, dy).rgb; }
        case 4u: { return textureSampleGrad(picture3, picture_samp, uv, dx, dy).rgb; }
        default: { return vec3f(1.0); }
    }
}

// How much of `light` reaches `p` (normal `n`, facing the light), per colour: 1 lit, 0 in its
// shadow, coloured behind see-through surfaces; filtered over 3x3 texels. Outside its shadow
// map: lit.
fn unshadowed(light: Light, p: vec3f, n: vec3f) -> vec3f {
    let layer = u32(light.extra.y + 0.5);
    if layer == 0u {
        return vec3f(1.0);
    }
    let size = max(frame.shadow.x, 1.0);
    let c0 = light.clip * vec4f(p, 1.0);
    if c0.w <= 1e-9 {
        return vec3f(1.0);
    }
    // A shadow texel's width at p, in metres (the clip matrix's y row scales metres to clip
    // units at w = 1); p moves along its normal by one and a half of them, against acne.
    let row = vec3f(light.clip[0].y, light.clip[1].y, light.clip[2].y);
    let texel = 2.0 * c0.w / (size * max(length(row), 1e-12));
    let c = light.clip * vec4f(p + n * (1.5 * texel * light.extra.w), 1.0);
    if c.w <= 1e-9 {
        return vec3f(1.0);
    }
    let ndc = c.xyz / c.w;
    if abs(ndc.x) > 1.0 || abs(ndc.y) > 1.0 || ndc.z < 0.0 || ndc.z > 1.0 {
        return vec3f(1.0);
    }
    let uv = ndc.xy * vec2f(0.5, -0.5) + 0.5;
    var lit = 0.0;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let at = uv + vec2f(f32(x), f32(y)) / size;
            lit += textureSampleCompareLevel(shadow_maps, shadow_samp, at, i32(layer - 1u), ndc.z);
        }
    }
    return vec3f(lit / 9.0) * let_through(layer - 1u, uv, c.z);
}

// What the see-through surfaces between a light and a point let through, per colour: the tint
// map's colour where the point (clip depth `z`, as fs_tint keeps it) lies behind the nearest
// of them, else white; over 3x3 texels.
fn let_through(layer: u32, uv: vec2f, z: f32) -> vec3f {
    if frame.shadow.z < 0.5 {
        return vec3f(1.0);
    }
    let size = i32(max(frame.shadow.y, 1.0));
    let at = vec2i(floor(uv * f32(size)));
    var sum = vec3f(0.0);
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let texel = clamp(at + vec2i(x, y), vec2i(0), vec2i(size - 1));
            let t = textureLoad(tint_maps, texel, i32(layer), 0);
            // Half floats keep 11 bits: a little slack.
            sum += select(vec3f(1.0), t.rgb, z > t.a + 2e-3 * abs(t.a) + 1e-4);
        }
    }
    return sum / 9.0;
}

// Diffuse and highlight from every light at `p` with normal `n` (facing the viewer), the
// highlight with exponent `shininess`.
struct Lit {
    diffuse: vec3f,
    highlight: vec3f,
};

// Light from one directional, point, spot or projector light reaching `p` (normal `n`): the
// direction to it and its colour there, black where it does not reach.
struct Incoming {
    l: vec3f,
    rgb: vec3f,
};

fn incoming(light: Light, kind: u32, p: vec3f, n: vec3f) -> Incoming {
    var out: Incoming;
    out.l = -light.direction.xyz;
    out.rgb = vec3f(0.0);
    var reach = 1.0;
    var tint = vec3f(1.0);
    if kind == 4u {
        // Only inside the projector's frustum, its picture's colour there.
        let at = picture_uv(light, p);
        if at.z <= 1e-9 {
            return out;
        }
        if any(abs(at.xy - 0.5) > vec2f(0.5)) {
            return out;
        }
        // The neighbours' spots in the picture; one behind the projector counts as no change.
        let ax = picture_uv(light, p + world_dx);
        let ay = picture_uv(light, p + world_dy);
        let dx = select(vec2f(0.0), ax.xy - at.xy, ax.z > 1e-9);
        let dy = select(vec2f(0.0), ay.xy - at.xy, ay.z > 1e-9);
        tint = picture(u32(light.extra.z + 0.5), at.xy, dx, dy);
    }
    // A parallel projector (an orthographic camera, its clip matrix's w row 0 0 0 1) throws
    // along its axis from everywhere alike, as a directional light.
    let parallel = kind == 4u
        && abs(light.clip[0].w) + abs(light.clip[1].w) + abs(light.clip[2].w) < 1e-12;
    if kind >= 2u && !parallel {
        let d = light.position.xyz - p;
        let dist2 = max(dot(d, d), 1e-8);
        out.l = d * inverseSqrt(dist2);
        if light.extra.x > 0.5 {
            reach = 1.0 / max(dist2, 1e-4);
        }
        if kind == 3u {
            let c = dot(-out.l, light.direction.xyz);
            reach *= smoothstep(light.direction.w, max(light.color.w, light.direction.w + 1e-4), c);
        }
    }
    if dot(n, out.l) <= 0.0 {
        return out;
    }
    // A relief's slope may face a light that stands behind the surface: it fades out just below
    // the horizon.
    let above = dot(pn_own_normal, out.l);
    if above < 0.0 {
        reach *= smoothstep(-0.1, 0.0, above);
    }
    out.rgb = light.color.rgb * tint * (reach * unshadowed(light, p, pn_own_normal));
    return out;
}

// Where direction `d` lies in an environment light's picture (environment.wgsl's equirect),
// the light turned by its `direction.x` radians about z.
fn env_uv(light: Light, d: vec3f) -> vec2f {
    let c = cos(light.direction.x);
    let s = sin(light.direction.x);
    let r = vec3f(c * d.x + s * d.y, c * d.y - s * d.x, d.z);
    return vec2f(0.5 - atan2(r.y, r.x) / (2.0 * PI), 0.5 - asin(clamp(r.z, -1.0, 1.0)) / PI);
}

// What a white matte surface with normal `n` shows under the environment light.
fn env_diffuse(light: Light, n: vec3f) -> vec3f {
    return textureSampleLevel(env_irradiance, env_samp, env_uv(light, n), 0.0).rgb * light.color.rgb;
}

// What a surface of `roughness` reflects along `r` from the environment light.
fn env_reflection(light: Light, r: vec3f, roughness: f32) -> vec3f {
    let lod = clamp(roughness, 0.0, 1.0) * light.direction.y;
    return textureSampleLevel(env_specular, env_samp, env_uv(light, r), lod).rgb * light.color.rgb;
}

// From `p` towards the viewer (not normalized): to the eye, or along a parallel view
// (`frame.eye.w` 0, `frame.eye.xyz` the direction).
fn to_viewer(p: vec3f) -> vec3f {
    return select(frame.eye.xyz, frame.eye.xyz - p, frame.eye.w > 0.5);
}

// A phong exponent as a roughness, for reflecting an environment.
fn phong_roughness(shininess: f32) -> f32 {
    return sqrt(2.0 / (shininess + 2.0));
}

// `open`: what ambient occlusion leaves of ambient and environment light.
fn lighting(p: vec3f, n: vec3f, shininess: f32, open: f32) -> Lit {
    var out: Lit;
    out.diffuse = vec3f(0.0);
    out.highlight = vec3f(0.0);
    let v = normalize(to_viewer(p));
    for (var i = 0u; i < min(frame.light_count, 16u); i++) {
        let light = frame.lights[i];
        let kind = u32(light.position.w + 0.5);
        if kind == 0u {
            out.diffuse += light.color.rgb * open;
            continue;
        }
        if kind == 5u {
            out.diffuse += env_diffuse(light, n) * open;
            out.highlight += env_reflection(light, reflect(-v, n), phong_roughness(shininess)) * open;
            continue;
        }
        let inc = incoming(light, kind, p, n);
        out.diffuse += inc.rgb * max(dot(n, inc.l), 0.0);
        let h = normalize(inc.l + v);
        out.highlight += inc.rgb * pow(max(dot(n, h), 0.0), shininess);
    }
    return out;
}

// Karis's fit of the split-sum's scale and bias for an environment's reflection (2014).
fn env_brdf(f0: vec3f, roughness: f32, ndv: f32) -> vec3f {
    let r = roughness * vec4f(-1.0, -0.0275, -0.572, 0.022) + vec4f(1.0, 0.0425, 1.04, -0.04);
    let a = min(r.x * r.x, exp2(-9.28 * ndv)) * r.x + r.y;
    let ab = vec2f(-1.04, 1.04) * a + r.zw;
    return f0 * ab.x + ab.y;
}

// A pbr material at `p` (normal `n`, facing the viewer) with straight colour `albedo` and
// alpha `a`: premultiplied diffuse plus reflections, which stay at full strength on
// see-through surfaces (glass reflects). Light units as phong's: a light of colour 1 head on
// gives a matte white surface 1, so the highlight carries the pi the diffuse leaves out. `open`
// as lighting()'s; `roughness` and `metallic` the material's.
fn pbr(p: vec3f, n: vec3f, albedo: vec3f, a: f32, open: f32, roughness: f32, metallic: f32) -> vec3f {
    let v = normalize(to_viewer(p));
    let rough = clamp(roughness, 0.03, 1.0);
    let alpha2 = pow(rough, 4.0);
    let metal = clamp(metallic, 0.0, 1.0);
    let f0 = mix(vec3f(0.04), albedo, metal);
    let ndv = max(dot(n, v), 1e-4);
    let k = (rough + 1.0) * (rough + 1.0) / 8.0;
    var diffuse = vec3f(0.0);
    var reflected = vec3f(0.0);
    for (var i = 0u; i < min(frame.light_count, 16u); i++) {
        let light = frame.lights[i];
        let kind = u32(light.position.w + 0.5);
        if kind == 0u {
            diffuse += light.color.rgb * (1.0 - metal) * open;
            continue;
        }
        if kind == 5u {
            diffuse += env_diffuse(light, n) * (1.0 - metal) * open;
            reflected += env_reflection(light, reflect(-v, n), rough) * env_brdf(f0, rough, ndv) * open;
            continue;
        }
        let inc = incoming(light, kind, p, n);
        let ndl = dot(n, inc.l);
        if ndl <= 0.0 {
            continue;
        }
        let h = normalize(inc.l + v);
        let ndh = max(dot(n, h), 0.0);
        let f = f0 + (1.0 - f0) * pow(1.0 - max(dot(v, h), 0.0), 5.0);
        let dd = ndh * ndh * (alpha2 - 1.0) + 1.0;
        let d = alpha2 / max(PI * dd * dd, 1e-8);
        let g = ndl / (ndl * (1.0 - k) + k) * ndv / (ndv * (1.0 - k) + k);
        diffuse += (1.0 - f) * (1.0 - metal) * inc.rgb * ndl;
        reflected += PI * d * g * f / (4.0 * ndl * ndv) * inc.rgb * ndl;
    }
    return albedo * a * diffuse + reflected;
}

// A wireframe's faces: 0 open, 1 filled, 2 hidden; 0 for a whole surface.
fn faces() -> u32 {
    return select(0u, u32(draw.wire.z + 0.5), draw.wire.x > 0.0);
}

// What the surface shows before any light, a wireframe's lines (`line`: their coverage) over its
// faces: premultiplied.
fn surface(t: vec4f, line: f32) -> vec4f {
    return dressed(cover(t), line);
}

// `base` (premultiplied, as cover() gives it) as surface() dresses it: times the lines' coverage,
// over a wireframe's filled faces.
fn dressed(base: vec4f, line: f32) -> vec4f {
    let c = base * line;
    if faces() != 1u {
        return c;
    }
    let f = vec4f(draw.fill.rgb * draw.fill.a, draw.fill.a);
    return c + f * (1.0 - c.a);
}

// What a fragment shows before any light, whole: premultiplied, its copy's opacity in it. For the
// passes that light nothing. Uses derivatives: call in uniform control flow.
fn pn_shown(v: VOut) -> vec4f {
    return dressed(base_cover(v, texel(v)), lines(v)) * pn_opacity(v);
}

// What the surface shows before any light: premultiplied, as the colour pass starts from.
fn cover(t: vec4f) -> vec4f {
    switch frame.mode {
        // The material: its colour (straight alpha) times its texture (premultiplied).
        case 0u: { return vec4f(draw.color.rgb * draw.color.a, draw.color.a) * t; }
        case 1u: { return t; }
        default: { return vec4f(1.0); }
    }
}

// What ambient occlusion leaves at this fragment: the pixel's own, unless it shows another
// surface (the map has one sample per pixel, the colour pass four at edges); then of its
// neighbours the one nearest the fragment's distance along the view. 1 where none is near (a
// surface the prepass did not see) or without occlusion.
fn occlusion(v: VOut) -> f32 {
    if frame.shadow.w < 0.5 {
        return 1.0;
    }
    let depth = dot(frame.view_z, vec4f(v.world, 1.0));
    let last = vec2i(textureDimensions(ao_map)) - 1;
    let at = vec2i(floor(v.pos.xy));
    let near = 0.01 * abs(depth) + 1e-4;
    let own = textureLoad(ao_map, clamp(at, vec2i(0), last), 0);
    if own.g > 0.0 && abs(own.g - depth) < near {
        return own.r;
    }
    var best = 1.0;
    var off = 3.0 * near;
    for (var y = -1; y <= 1; y++) {
        for (var x = -1; x <= 1; x++) {
            let a = textureLoad(ao_map, clamp(at + vec2i(x, y), vec2i(0), last), 0);
            let d = abs(a.g - depth);
            if a.g > 0.0 && d < off {
                off = d;
                best = a.r;
            }
        }
    }
    return best;
}

// A colour pass's fragment: its colour and the samples it covers.
struct Colour {
    @location(0) color: vec4f,
    @builtin(sample_mask) mask: u32,
};

// The colour pass's opaque pixels, writing depth.
@fragment
fn fs_solid(v: VOut) -> Colour {
    // An occluder: depth only, the colour as it is (it draws first, so that is the background);
    // a black cover black at its opacity, the colour's alpha.
    if draw.shading >= 3u {
        return Colour(vec4f(0.0, 0.0, 0.0, select(0.0, clamp(draw.color.a, 0.0, 1.0), draw.shading == 4u)), 0xffffffffu);
    }
    let line = coverage(v);
    let c = shade(v, occlusion(v), line.alpha);
    if c.a < OPAQUE || line.mask == 0u {
        discard;
    }
    return Colour(c, line.mask);
}

// The colour pass's see-through pixels, over what is behind them.
@fragment
fn fs_blend(v: VOut) -> Colour {
    let line = coverage(v);
    // Ambient occlusion holds what lies behind a see-through surface, not the surface.
    let c = shade(v, 1.0, line.alpha);
    if c.a >= OPAQUE || c.a < 0.002 || line.mask == 0u {
        discard;
    }
    return Colour(c, line.mask);
}

// The colour pass's draws that add their colour to what lies behind them, after everything
// else: their premultiplied colour is added, the alpha behind them stays (render::Pass::Add).
@fragment
fn fs_add(v: VOut) -> Colour {
    let line = coverage(v);
    let c = shade(v, 1.0, line.alpha);
    if c.a < 0.002 || line.mask == 0u {
        discard;
    }
    return Colour(c, line.mask);
}

// The normal of the surface with the height map's relief on it, from the change of position
// (`flat_dx`, `flat_dy`) and of height to the next pixels: no tangents needed. `n`: the
// surface's normal, unit; `rise`: where one unit of height goes; `change`: the height's change
// across and down.
//
// The raised surface is p + h rise. With its change px + hx rise across and py + hy rise down, it
// has the normal cross(px, py) + hx cross(rise, py) + hy cross(px, rise), which points to the side
// cross(px, py) does. `n` takes the place of the first term, so a round surface stays round.
fn pn_relief(n: vec3f, rise: vec3f, change: vec2f) -> vec3f {
    if all(change == vec2f(0.0)) {
        return n;
    }
    // Measured in pixels, so neither tiny nor huge scenes lose digits.
    let k = 1.0 / max(max(length(flat_dx), length(flat_dy)), 1e-30);
    let px = flat_dx * k;
    let py = flat_dy * k;
    let h = change * k;
    let across = cross(px, py);
    let side = select(-1.0, 1.0, dot(across, n) >= 0.0);
    let r = n * length(across) + side * (h.x * cross(rise, py) + h.y * cross(px, rise));
    let len2 = dot(r, r);
    if !(len2 > 1e-24) || !(len2 < 1e30) {
        return n;
    }
    return r * inverseSqrt(len2);
}

// The direction a normal map's texel holds: red along the picture, green up, blue out of the surface.
fn pn_direction(c: vec3f) -> vec3f {
    let own = clamp(pn_finite(c, 0.5), vec3f(0.0), vec3f(1.0));
    // Black, as where a picture is transparent, or not a number: flat.
    if all(own == vec3f(0.0)) {
        return vec3f(0.0, 0.0, 1.0);
    }
    let t = own * 2.0 - 1.0;
    // 8 bits hold no 0: the two values beside it, 127 and 128, count as flat (and a little more,
    // for the rounding of half floats).
    let none = 1.0 / 255.0 + 6e-4;
    let xy = sign(t.xy) * max(abs(t.xy) - none, vec2f(0.0)) / (1.0 - none);
    let up = (draw.maps.x & PN_NORMAL_DOWN) == 0u;
    return vec3f(vec2f(xy.x, select(-xy.y, xy.y, up)) * draw.relief.z, max(t.z, 0.02));
}

// The surface's normal bent by a normal map's direction `t`, on the relief of a height map where
// `change` says there is one; `n`, `rise` and `change` as in pn_relief. `ux`, `uy`: the change of
// the texture coordinates to the next pixels; `qx`, `qy`: that of the place in the model.
//
// In the model, before any scale, stand T along the picture's u, B at a right angle to it on the
// side the picture's up lies on, and the normal N. The direction is put together in these three and
// goes into the world as normals do: with Tw, Bw and `rise` for the three there, (x, y, z) becomes
// x cross(Bw, rise) + y cross(rise, Tw) + z cross(Tw, Bw). So the slopes stretch with the model as
// a height map's do. `n` takes the place of the last term, so a round surface stays round.
fn pn_bent(n: vec3f, rise: vec3f, change: vec2f, t: vec3f, ux: vec2f, uy: vec2f, qx: vec3f, qy: vec3f) -> vec3f {
    let k = 1.0 / max(max(length(qx), length(qy)), 1e-30);
    let ku = 1.0 / max(max(length(ux), length(uy)), 1e-30);
    let x = qx * k;
    let y = qy * k;
    let u = ux * ku;
    let v = uy * ku;
    // T and B as so many steps to the next pixel across and down.
    let turn = select(-1.0, 1.0, u.x * v.y - u.y * v.x >= 0.0);
    var ts = turn * vec2f(v.y, -u.y);
    var bs = turn * vec2f(v.x, -u.x);
    let along = x * ts.x + y * ts.y;
    let t_len = length(along);
    if !(t_len > 1e-6) || !(t_len < 1e6) {
        return pn_relief(n, rise, change);
    }
    ts /= t_len;
    bs -= ts * dot(x * bs.x + y * bs.y, along / t_len);
    let b_len = length(x * bs.x + y * bs.y);
    if !(b_len > 1e-6) || !(b_len < 1e6) {
        return pn_relief(n, rise, change);
    }
    bs /= b_len;
    // The relief's slopes along T and B, and the same three directions on it.
    let h = vec2f(dot(ts, change), dot(bs, change)) * k;
    let t1 = normalize(vec3f(1.0, 0.0, h.x));
    let b0 = vec3f(0.0, 1.0, h.y);
    let b1 = normalize(b0 - t1 * dot(b0, t1));
    let n1 = normalize(vec3f(-h, 1.0));
    let m = t1 * t.x + b1 * t.y + n1 * t.z;
    let tw = (flat_dx * ts.x + flat_dy * ts.y) * k;
    let bw = (flat_dx * bs.x + flat_dy * bs.y) * k;
    let across = cross(tw, bw);
    let side = select(-1.0, 1.0, dot(across, n) >= 0.0);
    let r = side * (m.x * cross(bw, rise) + m.y * cross(rise, tw)) + n * (m.z * length(across));
    let len2 = dot(r, r);
    if !(len2 > 1e-24) || !(len2 < 1e30) {
        return pn_relief(n, rise, change);
    }
    return r * inverseSqrt(len2);
}

// `c` with `other` in place of what is not a number or infinite. By the bits: a shader compiler may
// assume that floats are always numbers and fold a comparison away.
fn pn_finite(c: vec3f, other: f32) -> vec3f {
    return select(vec3f(other), c, (bitcast<vec3u>(c) & vec3u(0x7f800000u)) != vec3u(0x7f800000u));
}

// Whether this draw's vertices were moved by its height map.
fn is_moved() -> bool {
    return !PN_PROGRAM && (draw.maps.x & PN_MOVED) != 0u;
}

// Measures how the position changes to the next pixels. Uses derivatives: call in uniform control
// flow.
fn measure(v: VOut) {
    world_dx = dpdx(v.world);
    world_dy = dpdy(v.world);
    flat_dx = world_dx;
    flat_dy = world_dy;
    if is_moved() {
        flat_dx = dpdx(v.edge.xyz);
        flat_dy = dpdy(v.edge.xyz);
    }
}

// The normal of the surface a moved draw's relief lies on, unit: `n`, the normal before it moved,
// or that of the slope joining two faces at a hard edge. After measure().
fn joined_normal(v: VOut, n: vec3f) -> vec3f {
    let k = 1.0 / max(max(length(flat_dx), length(flat_dy)), 1e-30);
    let r = cross(flat_dx * k, flat_dy * k);
    let len2 = dot(r, r);
    if v.edge.w < 1e-3 || !(len2 > 1e-12) || !(len2 < 1e30) {
        return n;
    }
    return r * (inverseSqrt(len2) * select(-1.0, 1.0, dot(r, n) >= 0.0));
}

// The normal of a surface as its height map moved it, unit, on the side `n` points to, the normal
// before; after measure(). It is that of the triangle drawn, which the shadow maps hold too.
fn moved_normal(n: vec3f) -> vec3f {
    // Moving turns no triangle over in the picture's coordinates, so both cross products lie on
    // the same side of their surface.
    let side = select(-1.0, 1.0, dot(cross(flat_dx, flat_dy), n) >= 0.0);
    let k = 1.0 / max(max(length(world_dx), length(world_dy)), 1e-30);
    let r = side * cross(world_dx * k, world_dy * k);
    let len2 = dot(r, r);
    if !(len2 > 1e-12) || !(len2 < 1e30) {
        return n;
    }
    return r * inverseSqrt(len2);
}

// `open`: what ambient occlusion leaves of ambient and environment light; `line`: the lines'
// opacity at the fragment (coverage), 1 on a whole surface.
fn shade(v: VOut, open: f32, line: f32) -> vec4f {
    let t = texel(v);
    // Derivatives in uniform control flow, before any branch.
    measure(v);
    let uv_dx = dpdx(v.uv);
    let uv_dy = dpdy(v.uv);
    let r = density(v.uv);
    var n = v.normal;
    if dot(n, n) < 1e-12 {
        n = to_viewer(v.world);
    }
    n = normalize(n);
    if PN_PROGRAM && frame.mode <= 1u {
        let facing = select(-n, n, dot(n, to_viewer(v.world)) >= 0.0);
        return shade_program(v, t, facing, open, line, r);
    }
    var base: vec4f;
    switch frame.mode {
        case 0u, 1u: {
            base = surface(t, line);
        }
        case 2u: {
            base = vec4f(palette(draw.part), 1.0);
        }
        case 3u: {
            base = vec4f(fract(v.uv), 0.0, 1.0);
        }
        default: {
            base = vec4f(n * 0.5 + 0.5, 1.0);
        }
    }
    // Phong and pbr materials, and every one in the pictures geo and mat nodes show of
    // themselves (pbr there as phong without a highlight: a metal shows nothing but
    // reflections, and those pictures are about shape). Both sides answer alike: the normal is
    // turned to the viewer.
    let phong = draw.shading == 1u && frame.mode <= 1u;
    var own = n;
    if is_moved() {
        // A slope may face the viewer where the surface before it moved faced away.
        own = moved_normal(n);
        n = joined_normal(v, n);
    }
    let front = dot(own, to_viewer(v.world)) >= 0.0;
    pn_own_normal = select(-own, own, front);
    var facing = select(-n, n, front);
    var change = vec2f(0.0);
    if (draw.maps.x & PN_HEIGHT_MAP) != 0u {
        // White stands out on the side the model's normal points to; from behind it goes in.
        change = pn_height_change(v.tile, v.uv, uv_dx, uv_dy) * draw.relief.x;
        let raised = pn_relief(n, v.rise, change);
        facing = select(-raised, raised, front);
    }
    if (draw.maps.x & PN_NORMAL_MAP) != 0u {
        let qx = dpdx(v.own);
        let qy = dpdy(v.own);
        let t = pn_direction(pn_map(PN_NORMAL_MAP, v.tile, v.uv, uv_dx, uv_dy).rgb);
        if any(t.xy != vec2f(0.0)) {
            let bent = pn_bent(n, v.rise, change, t, uv_dx, uv_dy, qx, qy);
            facing = select(-bent, bent, front);
        }
    }
    var arrives = open;
    if (draw.maps.x & PN_OCCLUSION_MAP) != 0u {
        let o = pn_finite(pn_map(PN_OCCLUSION_MAP, v.tile, v.uv, uv_dx, uv_dy).rgb, 1.0);
        arrives *= clamp(o.r, 0.0, 1.0);
    }
    var emit = draw.emit.rgb;
    if (draw.maps.x & PN_EMIT_MAP) != 0u {
        // Within what a half float holds, with room for the light on top.
        emit = clamp(pn_finite(pn_map(PN_EMIT_MAP, v.tile, v.uv, uv_dx, uv_dy).rgb, 0.0), vec3f(0.0), vec3f(1e4));
    }
    emit = pn_glowing(emit, pn_glow(v));
    if draw.shading == 2u && frame.mode <= 1u && frame.shade_all == 0u {
        var roughness = draw.roughness;
        if (draw.maps.x & PN_ROUGHNESS_MAP) != 0u {
            roughness = clamp(pn_finite(pn_map(PN_ROUGHNESS_MAP, v.tile, v.uv, uv_dx, uv_dy).rgb, 0.0).g, 0.0, 1.0);
        }
        var metallic = draw.metallic;
        if (draw.maps.x & PN_METALLIC_MAP) != 0u {
            metallic = clamp(pn_finite(pn_map(PN_METALLIC_MAP, v.tile, v.uv, uv_dx, uv_dy).rgb, 0.0).b, 0.0, 1.0);
        }
        let albedo = clamp(base.rgb / max(base.a, 1e-6), vec3f(0.0), vec3f(1e4));
        let rgb = pbr(v.world, facing, albedo, base.a, arrives, roughness, metallic) + emit * base.a;
        base = vec4f(rgb, base.a);
    } else if phong || (frame.shade_all == 1u && frame.mode != 4u) {
        let lit = lighting(v.world, facing, draw.specular.w, arrives);
        var rgb = base.rgb * lit.diffuse;
        if phong {
            rgb += (lit.highlight * draw.specular.rgb + emit) * base.a;
        }
        base = vec4f(rgb, base.a);
    }
    if frame.overlay == 1u {
        let straight = clamp(base.rgb / max(base.a, 1e-6), vec3f(0.0), vec3f(1.0));
        base = vec4f(pn_overlay_tint(r, straight) * base.a, base.a);
    }
    // Last, so that highlights and reflections fade with the copy too.
    return base * pn_opacity(v);
}

// Wireframes with hidden faces: their depth, no colour (the pipeline writes none).
@fragment
fn fs_hide(v: VOut) -> @location(0) vec4f {
    return vec4f(0.0);
}

// ... then their lines where that depth is the nearest; the faces between leave the colour.
@fragment
fn fs_over(v: VOut) -> Colour {
    let line = coverage(v);
    return Colour(shade(v, 1.0, line.alpha), line.mask);
}

// For ambient occlusion, the opaque pixels as fs_solid draws them: the position and the distance
// along the view (0: nothing), and the normal turned to the viewer.
struct Prepass {
    @location(0) position: vec4f,
    @location(1) normal: vec4f,
};

@fragment
fn fs_prepass(v: VOut) -> Prepass {
    measure(v);
    if pn_shown(v).a < OPAQUE || adds() {
        discard;
    }
    var n = v.normal;
    if dot(n, n) < 1e-12 {
        n = to_viewer(v.world);
    }
    n = normalize(n);
    if is_moved() {
        n = moved_normal(n);
    }
    var out: Prepass;
    out.position = vec4f(v.world, max(dot(frame.view_z, vec4f(v.world, 1.0)), 1e-6));
    out.normal = vec4f(select(-n, n, dot(n, to_viewer(v.world)) >= 0.0), 1.0);
    return out;
}

// Depth only, from a light: only what is opaque (as the colour pass's alpha) casts a full
// shadow; the tint pass takes the rest.
@fragment
fn fs_shadow(v: VOut) {
    if pn_shown(v).a < OPAQUE {
        discard;
    }
}

// From a light, a see-through surface: what it lets through, multiplied with what lies before
// it along the ray (the blending), and its clip depth in alpha (blended to the nearest). With
// alpha a and straight colour c it passes (1 - a) of the light, tinted towards c, fully from
// alpha one half: (1 - a) * mix(1, c, min(2a, 1)). Opaque passes nothing, invisible passes
// all, and a cut-out's colourless clear texels tint nothing. The opaque parts of a see-through
// surface go in as black too, though the shadow map holds them: this map has its own, coarser
// texels, and without them a seam of untinted light would show where opaque meets see-through.
@fragment
fn fs_tint(v: VOut) -> @location(0) vec4f {
    let c = pn_shown(v);
    if c.a < 0.002 {
        discard;
    }
    let depth = (frame.clip * vec4f(v.world, 1.0)).z;
    if c.a >= OPAQUE {
        return vec4f(0.0, 0.0, 0.0, depth);
    }
    let straight = clamp(c.rgb / c.a, vec3f(0.0), vec3f(1.0));
    let through = (1.0 - c.a) * mix(vec3f(1.0), straight, min(2.0 * c.a, 1.0));
    return vec4f(through, depth);
}

// The measuring and data passes: an occluder writes nothing (as the cleared target) but hides
// what is behind it, a black cover counts as a surface in the data pass; a wireframe with
// filled faces as a whole surface. The measuring pass takes open wireframes where their lines
// cover at least half the pixel. The data pass takes them wherever their lines touch the pixel:
// the colour pass draws a line's soft edge there, and a thin line covers no pixel by half.
@fragment
fn fs_measure(v: VOut) -> @location(0) vec4f {
    let d = vec4f(dpdx(v.uv), dpdy(v.uv));
    let line = lines(v);
    if draw.shading >= 3u {
        return vec4f(0.0);
    }
    if line < 0.5 && faces() != 1u {
        discard;
    }
    return d;
}

@fragment
fn fs_data(v: VOut) -> @location(0) vec4f {
    let cut = sprite_alpha(v);
    let line = reach(v) * cut;
    let base = base_cover(v, texel(v));
    if draw.shading == 3u {
        return vec4f(0.0);
    }
    if draw.shading == 4u {
        return vec4f(v.uv, f32(draw.part + 1u), dot(frame.view_z, vec4f(v.world, 1.0)));
    }
    let open = faces() != 1u;
    if line <= 0.0 && open {
        discard;
    }
    // A surface that lets nearly all light through, such as a faint haze, is not what the pixel
    // shows: what lies behind it keeps the pixel. Open lines count by their material and a thin
    // line's fade, not by how much of the pixel they cover.
    let fade = select(1.0, line_fade(), draw.wire.x > 0.0) * cut;
    let seen = select(dressed(base, line * fade).a, dressed(base, 1.0).a * fade, open);
    if seen * pn_opacity(v) < FAINT {
        discard;
    }
    return vec4f(v.uv, f32(draw.part + 1u), dot(frame.view_z, vec4f(v.world, 1.0)));
}

// ---- Material programs ----

// A vertex of the model as pn_vertex gets and returns it: in the model's own space, before its
// placement and before a copy is turned, scaled and moved (`instance`: which copy, 0 without
// copies).
struct PnModelVertex {
    position: vec3f,
    normal: vec3f,
    uv: vec2f,
    instance: u32,
};

// What pn_surface gets at a pixel.
struct PnSurfaceIn {
    // Texture coordinates, 0..1 from the top left.
    uv: vec2f,
    // Where the pixel lies in the world.
    position: vec3f,
    // The surface's normal in the world, unit, turned towards the viewer.
    normal: vec3f,
    // From the surface towards the viewer, unit (towards the light in a light's shadow pass).
    view: vec3f,
    // The material's texture at uv (white without one; the render's input texture where the
    // render shows that), linear and premultiplied, times the copy's colour.
    texture: vec4f,
    // The part id.
    part: u32,
    // What the copy multiplies the light the surface gives off by. pn_material does it.
    glow: f32,
};

// How a surface looks: what pn_surface returns.
struct PnSurface {
    // Linear, premultiplied. Alpha below 0.998 is see-through, 0 cuts the surface out: in the
    // picture, in shadows and in the data output.
    color: vec4f,
    // PN_UNLIT, PN_PHONG or PN_PBR.
    lighting: u32,
    // The normal the lights see, in the world; zero for the surface's own.
    normal: vec3f,
    // Linear light the surface gives off by itself, added after the lights (times alpha).
    emit: vec3f,
    // Phong: the highlight's colour and exponent.
    specular: vec3f,
    shininess: f32,
    // Pbr: 0 a dielectric, 1 a metal; 0 a mirror, 1 matte.
    metallic: f32,
    roughness: f32,
};

const PN_UNLIT: u32 = 0u;
const PN_PHONG: u32 = 1u;
const PN_PBR: u32 = 2u;

// The surface as the draw's material makes it: its colour times the texture, its lighting and
// its numbers. A pn_surface may start from it.
fn pn_material(s: PnSurfaceIn) -> PnSurface {
    var o: PnSurface;
    o.color = cover(s.texture);
    o.lighting = select(PN_UNLIT, draw.shading, draw.shading <= 2u);
    o.normal = s.normal;
    // Constant materials give off nothing beyond their colour.
    o.emit = select(vec3f(0.0), pn_glowing(draw.emit.rgb, s.glow), draw.shading == 1u || draw.shading == 2u);
    o.specular = draw.specular.rgb;
    o.shininess = draw.specular.w;
    o.metallic = draw.metallic;
    o.roughness = draw.roughness;
    return o;
}

// The normal at a fragment turned towards the viewer, unit; the view direction where it has
// none (as shade() turns it).
fn facing_normal(v: VOut) -> vec3f {
    var n = v.normal;
    if dot(n, n) < 1e-12 {
        n = to_viewer(v.world);
    }
    n = normalize(n);
    return select(-n, n, dot(n, to_viewer(v.world)) >= 0.0);
}

fn surface_in(v: VOut, t: vec4f, facing: vec3f) -> PnSurfaceIn {
    let view = to_viewer(v.world);
    let len = length(view);
    let unit = select(facing, view / max(len, 1e-30), len > 1e-12 && len < 1e30);
    return PnSurfaceIn(v.uv, v.world, facing, unit, t, draw.part, pn_glow(v));
}

// What the surface shows before any light, premultiplied: the material's colour times `t`, or a
// program's pn_surface. The hook may sample textures: call in uniform control flow.
fn base_cover(v: VOut, t: vec4f) -> vec4f {
    if PN_PROGRAM && frame.mode <= 1u {
        return pn_surface(surface_in(v, t, facing_normal(v))).color;
    }
    return cover(t);
}

// shade() for a program: pn_surface's colour, lit as it says. `facing` as shade() turns the
// normal, `r` the overlay's density.
fn shade_program(v: VOut, t: vec4f, facing: vec3f, open: f32, line: f32, r: f32) -> vec4f {
    let s = pn_surface(surface_in(v, t, facing));
    var base = dressed(s.color, line);
    // The hook's normal, unit; the surface's own where it gives none. A unit normal is taken as
    // it is, so a program that keeps it shades exactly as the material.
    var n = s.normal;
    let len2 = dot(n, n);
    if !(len2 > 1e-12) || !(len2 < 1e30) {
        n = facing;
    } else if abs(len2 - 1.0) > 1e-5 {
        n = n * inverseSqrt(len2);
    }
    pn_own_normal = n;
    let phong = s.lighting == PN_PHONG;
    // As shade(): in the pictures geo and mat nodes show of themselves everything answers the
    // lights as phong without a highlight.
    if s.lighting == PN_PBR && frame.shade_all == 0u {
        let albedo = clamp(base.rgb / max(base.a, 1e-6), vec3f(0.0), vec3f(1e4));
        let rgb = pbr(v.world, n, albedo, base.a, open, s.roughness, s.metallic) + s.emit * base.a;
        base = vec4f(rgb, base.a);
    } else if phong || frame.shade_all == 1u {
        let lit = lighting(v.world, n, s.shininess, open);
        var rgb = base.rgb * lit.diffuse;
        if phong {
            rgb += (lit.highlight * s.specular + s.emit) * base.a;
        }
        base = vec4f(rgb, base.a);
    } else if any(s.emit != vec3f(0.0)) {
        base = vec4f(base.rgb + s.emit * base.a, base.a);
    }
    if frame.overlay == 1u {
        let straight = clamp(base.rgb / max(base.a, 1e-6), vec3f(0.0), vec3f(1.0));
        base = vec4f(pn_overlay_tint(r, straight) * base.a, base.a);
    }
    // Last, so that highlights and reflections fade with the copy too.
    return base * pn_opacity(v);
}
