// The camera's picture with the surface's outline over it: a circle at the top left corner, a
// line along each edge, thin lines at the quarters. in0: the camera.
// @param corner_tl vec2 = [0, 0] 0..1
// @param corner_tr vec2 = [1, 0] 0..1
// @param corner_br vec2 = [1, 1] 0..1
// @param corner_bl vec2 = [0, 1] 0..1

// Where the camera's point q lies on the surface: the inverse of the map in
// camera_to_surface.wgsl, by its adjugate.
fn to_surface(q: vec2f) -> vec3f {
    let a = params.corner_tl;
    let b = params.corner_tr;
    let c = params.corner_br;
    let d = params.corner_bl;
    let s = a - b + c - d;
    let e = b - c;
    let f = d - c;
    let det = e.x * f.y - e.y * f.x;
    if (abs(det) < 1e-9) {
        return vec3f(-1.0, -1.0, 1.0);
    }
    let g = (s.x * f.y - s.y * f.x) / det;
    let h = (e.x * s.y - e.y * s.x) / det;
    let x = vec3f(b - a + g * b, g);
    let y = vec3f(d - a + h * d, h);
    let z = vec3f(a, 1.0);
    let p = vec3f(q, 1.0);
    return vec3f(dot(cross(y, z), p), dot(cross(z, x), p), dot(cross(x, y), p));
}

// How near p is to a line of the surface at `at` along one axis, 1 on it, in pixels of `width`.
fn line(p: f32, at: f32, width: f32) -> f32 {
    return 1.0 - smoothstep(width * 0.5, width * 0.5 + 1.0, abs(p - at) / max(fwidth(p), 1e-6));
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let t = to_surface(v.uv);
    let p = t.xy / select(t.z, 1e-9, abs(t.z) < 1e-9);
    let slack = vec2f(fwidth(p.x), fwidth(p.y)) * 1.5;
    var edge = 0.0;
    var quarter = 0.0;
    for (var i = 0; i <= 4; i++) {
        let at = f32(i) * 0.25;
        let l = max(line(p.x, at, 1.5), line(p.y, at, 1.5));
        if (i == 0 || i == 4) {
            edge = max(edge, l);
        } else {
            quarter = max(quarter, l);
        }
    }
    if (any(p < -slack) || any(p > vec2f(1.0) + slack)) {
        edge = 0.0;
        quarter = 0.0;
    }
    let pixels = distance(v.uv * pn.resolution.xy, params.corner_tl * pn.resolution.xy);
    let ring = 1.0 - smoothstep(1.5, 2.5, abs(pixels - 0.012 * pn.resolution.x));
    let camera = pn_unpremultiply(textureSampleLevel(in0, pn_clamp, v.uv, 0.0)).rgb;
    let lined = mix(camera, vec3f(0.1, 0.9, 0.9), max(edge, 0.35 * quarter));
    return vec4f(mix(lined, vec3f(1.0, 0.35, 0.05), ring), 1.0);
}
