// tex.blur with a map: one axis of a Gaussian whose radius changes from pixel to pixel. The node
// runs the stages in order, `stage`, `axis`, `radii` and `cell` set by the node:
//
// RADII    the map (in0) as a radius in pixels per pixel of the picture, in red.
// SHORT, SHORT_RADII   the picture (in0) and its radii (in1) shrunk along the axis to cells of
//          up to 8 pixels, for radii a loop over the pixels would take too long for.
// BLUR     the picture (in0), its radii (in1) and, for large radii, both shrunk (in2, in3).
//
// A neighbour counts only as far as it is blurred itself: its weight is the Gaussian of the
// smaller of the two radii, the pixel's own and the neighbour's. So a sharp thing does not bleed
// into a blurred ground around it, and a blurred pixel does not reach into a sharp one.

const RADII: i32 = 0;
const SHORT: i32 = 1;
const SHORT_RADII: i32 = 2;

// Within this distance a blur reads pixel by pixel, beyond it cell by cell, at most so many to one
// side.
const NEAR: f32 = 64.0;
const CELLS: i32 = 128;
// Samples across a cell.
const SAMPLES: i32 = 8;

fn pn_pick(m: vec4f) -> f32 {
    switch params.channel {
        case channel_red: { return m.r; }
        case channel_green: { return m.g; }
        case channel_blue: { return m.b; }
        case channel_alpha: { return m.a; }
        default: { return pn_luma(m.rgb); }
    }
}

// x, or 0 where it is no finite number, told by the bits: a compiler may assume there is no NaN.
fn pn_finite(x: f32) -> f32 {
    return select(x, 0.0, (bitcast<u32>(x) & 0x7f800000u) == 0x7f800000u);
}

fn pn_radii(v: PnVertex) -> vec4f {
    var m: vec4f;
    if (all(textureDimensions(in0) == vec2u(pn.resolution))) {
        m = textureLoad(in0, vec2i(v.pos.xy), 0);
    } else {
        m = pn_area(in0, pn_clamp, v.uv, vec2f(textureDimensions(in0)) * pn.texel);
    }
    let x = clamp(pn_finite(pn_pick(m)), 0.0, 1.0);
    return vec4f(mix(params.radii.x, params.radii.y, x), 0.0, 0.0, 1.0);
}

// A cell: the mean of its pixels weighted by their radii, as sharp ones add nothing to a wide
// blur. Times the share of the cell that is blurred, which the radii give in green, their mean
// (times the share too) in red: with the share multiplied in, samples between two cells mix them
// right.
fn pn_short(v: PnVertex) -> vec4f {
    var color = vec4f(0.0);
    var sum = 0.0;
    var squares = 0.0;
    for (var i = 0; i < SAMPLES; i++) {
        let o = ((f32(i) + 0.5) / f32(SAMPLES) - 0.5) * pn.texel * params.axis;
        let r = textureSampleLevel(in1, pn_clamp, v.uv + o, 0.0).r;
        color += r * textureSampleLevel(in0, pn_clamp, v.uv + o, 0.0);
        sum += r;
        squares += r * r;
    }
    if (sum <= 0.0) {
        return vec4f(0.0);
    }
    let share = sum * sum / (squares * f32(SAMPLES));
    if (params.stage == SHORT) {
        return color / sum * share;
    }
    return vec4f(squares / sum * share, share, 0.0, 1.0);
}

// The weight of a neighbour `d` pixels away that is blurred by `theirs`, for a pixel blurred by
// `own`. Three standard deviations to the radius, as without a map.
fn pn_weight(d: f32, own: f32, theirs: f32) -> f32 {
    let r = min(own, theirs);
    if (r < 0.5) {
        return 0.0;
    }
    let x = d / max(r / 3.0, 0.3);
    return exp(-0.5 * x * x);
}

fn pn_outside(uv: vec2f) -> bool {
    return any(uv < vec2f(0.0)) || any(uv > vec2f(1.0));
}

// The radius at `uv`. Beyond the edges of a picture that is transparent there, the pixel's own:
// the picture fades out as it does without a map.
fn pn_theirs(uv: vec2f, own: f32) -> f32 {
    if (params.extend == extend_zero && pn_outside(uv)) {
        return own;
    }
    return pn_extend(in1, uv, params.extend).r;
}

struct PnCell { color: vec4f, weight: f32 }

// What the cell at `uv`, `d` pixels away, adds: as much as its pixels would.
fn pn_far(uv: vec2f, d: f32, own: f32) -> PnCell {
    // Beyond the edges the pixels themselves: held, the edge pixel goes on, not its cell.
    if (params.extend <= extend_zero && pn_outside(uv)) {
        let w = params.cell * pn_weight(d, own, pn_theirs(uv, own));
        return PnCell(w * pn_extend(in0, uv, params.extend), w);
    }
    let r = pn_extend(in3, uv, params.extend);
    let w = params.cell * pn_weight(d, own, r.x / max(r.y, 1e-4));
    return PnCell(w * pn_extend(in2, uv, params.extend), w * r.y);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    if (params.stage == RADII) {
        return pn_radii(v);
    }
    if (params.stage == SHORT || params.stage == SHORT_RADII) {
        return pn_short(v);
    }
    let p = vec2i(v.pos.xy);
    let here = textureLoad(in0, p, 0);
    let own = textureLoad(in1, p, 0).r;
    if (own < 0.5) {
        return here;
    }
    let stp = params.axis * pn.texel;
    var sum = here;
    var total = 1.0;
    let n = i32(ceil(min(own, NEAR)));
    for (var i = 1; i <= n; i++) {
        let o = f32(i) * stp;
        let a = pn_weight(f32(i), own, pn_theirs(v.uv + o, own));
        let b = pn_weight(f32(i), own, pn_theirs(v.uv - o, own));
        sum += a * pn_extend(in0, v.uv + o, params.extend) + b * pn_extend(in0, v.uv - o, params.extend);
        total += a + b;
    }
    if (own <= NEAR) {
        return sum / total;
    }
    // Further out only what is blurred widely counts, and that is smooth enough for cells.
    let cells = min(i32(ceil((own - NEAR) / params.cell)), CELLS);
    for (var i = 0; i < cells; i++) {
        let d = NEAR + 0.5 + (f32(i) + 0.5) * params.cell;
        let a = pn_far(v.uv + d * stp, d, own);
        let b = pn_far(v.uv - d * stp, d, own);
        sum += a.color + b.color;
        total += a.weight + b.weight;
    }
    return sum / total;
}
