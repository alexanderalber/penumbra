// The part of a camera's picture between four corners, seen square-on. in0: the camera.
// The corners are places in the camera's picture, 0 to 1 from its top left.
// @param corner_tl vec2 = [0, 0] 0..1 -- where the camera sees the surface's top left corner
// @param corner_tr vec2 = [1, 0] 0..1 -- its top right corner
// @param corner_br vec2 = [1, 1] 0..1 -- its bottom right corner
// @param corner_bl vec2 = [0, 1] 0..1 -- its bottom left corner

// Where the surface's point p (0 to 1) lies in the camera's picture: the projective map that
// takes the unit square to the four corners.
fn to_camera(p: vec2f) -> vec2f {
    let a = params.corner_tl;
    let b = params.corner_tr;
    let c = params.corner_br;
    let d = params.corner_bl;
    let s = a - b + c - d;
    let e = b - c;
    let f = d - c;
    let det = e.x * f.y - e.y * f.x;
    if (abs(det) < 1e-9) {
        return vec2f(-1.0);
    }
    let g = (s.x * f.y - s.y * f.x) / det;
    let h = (e.x * s.y - e.y * s.x) / det;
    let w = g * p.x + h * p.y + 1.0;
    if (w <= 1e-6) {
        return vec2f(-1.0);
    }
    return (a + (b - a + g * b) * p.x + (d - a + h * d) * p.y) / w;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    // Four samples per pixel, for a camera finer than the picture made here.
    let step = 0.25 * pn.texel;
    var sum = vec4f(0.0);
    for (var i = 0; i < 4; i++) {
        let side = vec2f(f32(i % 2) * 2.0 - 1.0, f32(i / 2) * 2.0 - 1.0);
        let q = to_camera(v.uv + side * step);
        // Beyond the camera's picture nothing is known: black, and the same in every picture.
        if (all(q >= vec2f(0.0)) && all(q <= vec2f(1.0))) {
            sum += textureSampleLevel(in0, pn_clamp, q, 0.0);
        }
    }
    return vec4f(sum.rgb * 0.25, 1.0);
}
