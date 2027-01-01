// tex.bloom: bright parts glow beyond their edges. The node runs the stages in order, `stage` and
// the params after it set by the node:
//
// BRIGHT   the picture's bright parts (in0), halved.
// DOWN     a level (in0) halved.
// UP       a level (in0) plus the sum of the wider ones (in1), by `weights`.
// SMOOTH   the glow (in0) after the glow so far (in1), which keeps the share `keep`.
// RESULT   the picture (in0) and its glow (in1), times `gain`.
//
// A level halves the one before exactly, pixels 2i and 2i + 1 into i, whatever the size, and keeps
// the light that leaves the picture: its first two pixels lie before the picture, and the last one
// may lie behind it. So nothing shifts or piles up at an edge, and the chain is the same linear
// filter for every pixel: the picture on endless black.

const BRIGHT: i32 = 0;
const DOWN: i32 = 1;
const UP: i32 = 2;
const SMOOTH: i32 = 3;

// The brightest a pixel counts, below the largest half float.
const MOST: f32 = 60000.0;

// Finite by the bits: a shader compiler may assume floats are never NaN and fold `x != x` away.
fn pn_finite(v: vec4f) -> bool {
    return all((bitcast<vec4u>(v) & vec4u(0x7f800000u)) != vec4u(0x7f800000u));
}

fn pn_brightest(c: vec3f) -> f32 {
    return max(c.r, max(c.g, c.b));
}

// What of a pixel glows: the whole colour, faded in from `threshold` on, so its hue stays. By the
// brightest channel, as a blue lamp is as bright as a white one but has a tenth of its luminance.
// On straight colour, so a picture that fades out keeps its glow in proportion.
fn pn_bright(c: vec4f) -> vec3f {
    if (!pn_finite(c)) {
        return vec3f(0.0);
    }
    let rgb = clamp(c.rgb, vec3f(0.0), vec3f(MOST));
    let x = pn_brightest(rgb) / clamp(c.a, 1e-4, 1.0);
    let t = params.threshold;
    // A ramp that ends where it starts is a division by 0.
    let end = t + params.soft;
    return rgb * select(step(t, x), smoothstep(t, end, x), end > t);
}

// Halved with the weights 1 5 10 10 5 1 across and down, soft enough that a small light moving on
// keeps the shape of its glow. Every pixel of the source gives the same in sum, so the glow does
// not flicker either.
fn pn_down(v: PnVertex) -> vec3f {
    // The first of the 6 x 6 pixels read. A level's pixel 2 is the picture's first.
    var first = (vec2i(v.pos.xy) - 2) * 2 - 2;
    if (params.stage == DOWN) {
        first += 2;
    }
    let size = vec2i(textureDimensions(in0));
    var sum = vec3f(0.0);
    for (var j = 0; j < 6; j++) {
        for (var i = 0; i < 6; i++) {
            let p = first + vec2i(i, j);
            if (any(p < vec2i(0)) || any(p >= size)) {
                continue;
            }
            // 1, 5, 10 by the distance from the middle.
            let d = abs(vec2f(f32(i), f32(j)) - 2.5);
            let w = select(select(vec2f(1.0), vec2f(5.0), d < vec2f(2.0)), vec2f(10.0), d < vec2f(1.0));
            let c = textureLoad(in0, p, 0);
            if (params.stage == BRIGHT) {
                sum += w.x * w.y * pn_bright(c);
            } else {
                sum += w.x * w.y * c.rgb;
            }
        }
    }
    return sum / 1024.0;
}

// The level `t`, half as fine, at pixel `p` of the finer one, counted from the picture's first.
// The same weights again: of the three nearest pixels across, 10 for the middle one, 5 for the
// one `p` leans to and 1 for the other. The first two share a sample between them.
fn pn_up(t: texture_2d<f32>, p: vec2i) -> vec3f {
    let lean = vec2f(p & vec2i(1)) * 2.0 - 1.0;
    let size = vec2f(textureDimensions(t));
    let middle = vec2f(p >> vec2u(1u)) + 2.5;
    let near = (middle + lean / 3.0) / size;
    let far = (middle - lean) / size;
    return (225.0 * textureSampleLevel(t, pn_clamp, near, 0.0).rgb
        + 15.0 * textureSampleLevel(t, pn_clamp, vec2f(far.x, near.y), 0.0).rgb
        + 15.0 * textureSampleLevel(t, pn_clamp, vec2f(near.x, far.y), 0.0).rgb
        + textureSampleLevel(t, pn_clamp, far, 0.0).rgb) / 256.0;
}

fn pn_result(v: PnVertex) -> vec4f {
    let src = pn_pixel(in0, v);
    let light = clamp(pn_up(in1, vec2i(v.pos.xy)) * params.gain, vec3f(0.0), vec3f(MOST));
    // The light covers as much as it is bright, so it also shows over what lies behind a
    // transparent picture, and nodes that divide by alpha keep it.
    var glow = vec4f(light, min(pn_brightest(light), 1.0));
    if (params.mode == mode_glow) {
        return glow;
    }
    if (params.mode == mode_screen) {
        // Each channel takes the share of the light that it has room for below 1.
        let soft = soft_limit(vec4f(light, 0.0), 0.0, 1.0, 0.5).rgb;
        glow = vec4f(soft, pn_brightest(soft));
        return src + glow * (1.0 - clamp(src, vec4f(0.0), vec4f(1.0)));
    }
    return vec4f(src.rgb + glow.rgb, src.a + glow.a * (1.0 - clamp(src.a, 0.0, 1.0)));
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    switch params.stage {
        case BRIGHT, DOWN: {
            return vec4f(pn_down(v), 1.0);
        }
        case UP: {
            let here = textureLoad(in0, vec2i(v.pos.xy), 0).rgb;
            return vec4f(params.weights.x * here + params.weights.y * pn_up(in1, vec2i(v.pos.xy) - 2), 1.0);
        }
        case SMOOTH: {
            let p = vec2i(v.pos.xy);
            return vec4f(mix(textureLoad(in0, p, 0).rgb, textureLoad(in1, p, 0).rgb, params.keep), 1.0);
        }
        default: {
            return pn_result(v);
        }
    }
}

