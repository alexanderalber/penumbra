// tex.level: input levels, gamma, contrast, brightness, invert and opacity, on straight colour:
// on each channel by itself, or on the brightness, with the colour scaled along.

fn steps(x: vec3f) -> vec3f {
    var v = (x - params.black) / max(params.white - params.black, 1e-6);
    v = pow(max(v, vec3f(0.0)), vec3f(1.0 / params.gamma));
    v = (v - 0.5) * params.contrast + 0.5;
    v = v * params.brightness;
    if (params.invert != 0u) {
        v = 1.0 - v;
    }
    return v;
}

// Brightness below which a pixel has no colour worth scaling: 3 steps of an 8-bit camera picture.
const DARK: f32 = 0.001;

// The steps on the brightness. Black has no hue to keep, so what the steps lift it to is grey.
// That grey fades out up to DARK; without it the noise in the dark would come out in full colour.
// A negative channel counts as 0: with it in the sum, a strong colour could have no brightness.
// The steps can leave every number behind, and infinity times 0 is none, so each result is held.
const MOST: f32 = 1e30;

fn by_luminance(rgb: vec3f) -> vec3f {
    let c = clamp(rgb, vec3f(0.0), vec3f(MOST));
    let l = pn_luma(c);
    let to = clamp(steps(vec3f(l, 0.0, 0.0)).xy, vec2f(0.0), vec2f(MOST));
    let grey = min(to.y * max(1.0 - l / DARK, 0.0), to.x);
    if (l <= 0.0) {
        return vec3f(grey);
    }
    return min(c * min((to.x - grey) / l, MOST) + grey, vec3f(MOST));
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let c = pn_unpremultiply(textureSampleLevel(in0, pn_clamp, v.uv, 0.0));
    var rgb: vec3f;
    if (params.mode == mode_luminance) {
        rgb = by_luminance(c.rgb);
    } else {
        rgb = steps(c.rgb);
    }
    let a = clamp(c.a * params.opacity, 0.0, 1.0);
    return vec4f(rgb * a, a);
}
