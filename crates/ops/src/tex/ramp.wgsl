// tex.ramp: the lookup row in in0 (the node fills it from the keys) spread over the picture.

/// The places across a pixel that are averaged once the ramp is moved or repeated.
const TAPS: u32 = 16u;

/// The colour at `t`, the place along the shape: 0 to 1 on a straight way, any number of turns
/// around the centre.
fn colour(t: f32) -> vec4f {
    var u: f32;
    if params.shape == shape_circular {
        // The phase turns the picture, so the line where the last ramp meets the first turns along.
        u = fract(t - params.phase) * params.repeat;
    } else {
        // Taps left of the centre of the rings lie on its other side.
        let place = select(t, abs(t), params.shape == shape_radial);
        u = place * params.repeat - params.phase;
    }
    switch params.extend {
        case extend_repeat: {
            u = fract(u);
        }
        case extend_mirror: {
            u = 1.0 - abs(1.0 - 2.0 * fract(u * 0.5));
        }
        default: {}
    }
    let n = f32(textureDimensions(in0).x);
    let x = (clamp(u, 0.0, 1.0) * (n - 1.0) + 0.5) / n;
    return textureSampleLevel(in0, pn_clamp, vec2f(x, 0.5), 0.0);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let p = v.uv - params.center;
    // The place along the shape, and how much of it one pixel spans.
    var t: f32;
    var pixel: f32;
    switch params.shape {
        case shape_vertical: {
            t = 1.0 - v.uv.y;
            pixel = 1.0 / pn.resolution.y;
        }
        case shape_radial: {
            t = length(p * vec2f(pn.resolution.x / pn.resolution.y, 1.0)) * 2.0;
            pixel = 2.0 / pn.resolution.y;
        }
        case shape_circular: {
            t = atan2(-p.y, p.x) / 6.2831853;
            pixel = 1.0 / (6.2831853 * max(length(p * pn.resolution), 0.5));
        }
        default: {
            t = v.uv.x;
            pixel = 1.0 / pn.resolution.x;
        }
    }
    if params.repeat == 1.0 && params.phase == 0.0 && params.extend == extend_hold {
        return colour(t);
    }
    // No further than the ramp takes to come round again: repeats finer than a pixel then give
    // their average exactly, where taps further apart would draw patterns of their own.
    let period = select(1.0, 2.0, params.extend == extend_mirror);
    let span = min(pixel, period / max(params.repeat, 1e-6));
    var sum = vec4f(0.0);
    for (var i = 0u; i < TAPS; i++) {
        sum += colour(t + ((f32(i) + 0.5) / f32(TAPS) - 0.5) * span);
    }
    return sum / f32(TAPS);
}
