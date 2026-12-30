// tex.composite: in1 onto in0, premultiplied; `swap` exchanges them; the fold lays in2, in3, ...
// on in turn. Fading a layer is tex.level's opacity, not a param here.

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let lower = pn_pixel(in0, v);
    let upper = pn_pixel(in1, v);
    let a = select(lower, upper, params.swap != 0u);
    let b = select(upper, lower, params.swap != 0u);
    // Straight colours, for the modes that blend colours.
    let x = pn_unpremultiply(a).rgb;
    let y = pn_unpremultiply(b).rgb;
    switch params.op {
        case op_add: {
            return a + b;
        }
        case op_multiply: {
            return a * b;
        }
        case op_screen: {
            return a + b - a * b;
        }
        case op_subtract: {
            return vec4f(a.rgb - b.rgb, a.a);
        }
        case op_difference: {
            return vec4f(abs(a.rgb - b.rgb), max(a.a, b.a));
        }
        case op_maximum: {
            return max(a, b);
        }
        case op_minimum: {
            return min(a, b);
        }
        case op_average: {
            return (a + b) * 0.5;
        }
        case op_inside: {
            return b * a.a;
        }
        case op_outside: {
            return b * (1.0 - a.a);
        }
        case op_xor: {
            return b * (1.0 - a.a) + a * (1.0 - b.a);
        }
        case op_exclude: {
            // Written as a mix towards the inverse, which stays at or above 0 for x above 1.
            let k = clamp(y, vec3f(0.0), vec3f(1.0));
            return blended(mix(x, max(1.0 - x, vec3f(0.0)), k), a, b);
        }
        case op_divide: {
            // Black in the layer gives black: the quotient would leave the range of half floats.
            return blended(select(vec3f(0.0), x / max(y, vec3f(1e-4)), y > vec3f(1e-4)), a, b);
        }
        case op_overlay: {
            let u = encoded(x);
            let o = encoded(y);
            let c = select(1.0 - 2.0 * (1.0 - u) * (1.0 - o), 2.0 * u * o, u < vec3f(0.5));
            return blended(decoded(c, x), a, b);
        }
        case op_soft_light: {
            let u = encoded(x);
            let o = encoded(y);
            let d = select(sqrt(u), ((16.0 * u - 12.0) * u + 4.0) * u, u <= vec3f(0.25));
            let dark = u - (1.0 - 2.0 * o) * u * (1.0 - u);
            let light = u + (2.0 * o - 1.0) * (d - u);
            return blended(decoded(select(light, dark, o <= vec3f(0.5)), x), a, b);
        }
        case op_dodge: {
            let c = min(encoded(x) / max(1.0 - encoded(y), vec3f(1e-4)), vec3f(1.0));
            return blended(decoded(c, x), a, b);
        }
        case op_burn: {
            let c = 1.0 - min((1.0 - encoded(x)) / max(encoded(y), vec3f(1e-4)), vec3f(1.0));
            return blended(decoded(c, x), a, b);
        }
        case op_hue: {
            return blended(set_lum(set_sat(y, sat(x)), lum(x)), a, b);
        }
        case op_saturation: {
            return blended(set_lum(set_sat(x, sat(y)), lum(x)), a, b);
        }
        case op_color: {
            return blended(set_lum(y, lum(x)), a, b);
        }
        case op_luminosity: {
            return blended(set_lum(x, lum(y)), a, b);
        }
        case op_darker_color: {
            return blended(select(x, y, lum(y) < lum(x)), a, b);
        }
        case op_lighter_color: {
            return blended(select(x, y, lum(y) > lum(x)), a, b);
        }
        case op_atop: {
            return b * a.a + a * (1.0 - b.a);
        }
        default: {
            return b + a * (1.0 - b.a);
        }
    }
}

fn lum(c: vec3f) -> f32 {
    return dot(c, vec3f(0.3, 0.59, 0.11));
}

// `c` moved to luminance `l`, brought back into 0 to 1 without changing its hue (the W3C
// compositing spec's SetLum and ClipColor). Values above 1 (HDR) are left as they are.
fn set_lum(c: vec3f, l: f32) -> vec3f {
    let d = c + (l - lum(c));
    let m = lum(d);
    let lo = min(d.r, min(d.g, d.b));
    let hi = max(d.r, max(d.g, d.b));
    var o = d;
    if lo < 0.0 && m - lo > 1e-6 {
        o = m + (o - m) * m / (m - lo);
    }
    if hi > 1.0 && m <= 1.0 && hi - m > 1e-6 {
        o = m + (o - m) * (1.0 - m) / (hi - m);
    }
    return o;
}

fn sat(c: vec3f) -> f32 {
    return max(c.r, max(c.g, c.b)) - min(c.r, min(c.g, c.b));
}

// `c` stretched to saturation `s` with its darkest channel at 0 (the W3C compositing spec's
// SetSat). A grey has no hue to stretch and gives black.
fn set_sat(c: vec3f, s: f32) -> vec3f {
    let lo = min(c.r, min(c.g, c.b));
    let range = sat(c);
    if range < 1e-6 {
        return vec3f(0.0);
    }
    return (c - lo) / range * s;
}

// The blended colour `o` where both pictures are, each alone elsewhere; premultiplied out.
fn blended(o: vec3f, a: vec4f, b: vec4f) -> vec4f {
    let rgb = o * a.a * b.a + b.rgb * (1.0 - a.a) + a.rgb * (1.0 - b.a);
    return vec4f(rgb, b.a + a.a * (1.0 - b.a));
}

// The formulas of overlay, soft_light, dodge and burn are made for sRGB values: 0.5 is the grey
// halfway to the eye, which in linear light is 0.21.
fn encoded(c: vec3f) -> vec3f {
    let v = clamp(c, vec3f(0.0), vec3f(1.0));
    return select(1.055 * pow(v, vec3f(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3f(0.0031308));
}

// Back to linear light, plus what the picture below (`x`) had above 1, so its highlights stay.
fn decoded(c: vec3f, x: vec3f) -> vec3f {
    let v = clamp(c, vec3f(0.0), vec3f(1.0));
    let light = select(pow((v + 0.055) / 1.055, vec3f(2.4)), v / 12.92, v <= vec3f(0.04045));
    return light + max(x - 1.0, vec3f(0.0));
}
