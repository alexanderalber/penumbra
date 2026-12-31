// Slow swells for a height map on a sphere: grey, flowing all the time. Keep the picture small, about
// 200 pixels wide: in a large one neighbours differ by less than the number format can hold, and
// polished metal shows the steps as grain.
// The noise is taken at the point on the sphere, so it has no seam and no pinched poles.
// @param size float = 1.3 0.5..5 -- how many swells: higher is finer
// @param speed float = 0.16 0..1 -- how fast they flow

// The point of a unit sphere at texture coordinates `uv`, as geo.primitive lays them.
fn on_sphere(uv: vec2f) -> vec3f {
    let around = uv.x * 6.2831853;
    let down = uv.y * 3.14159265;
    return vec3f(-sin(down) * sin(around), sin(down) * cos(around), cos(down));
}

// Noise that moves down the sphere, `rate` cells per second. pn_drift keeps it smooth for days.
fn moving(p: vec3f, rate: f32, seed: u32) -> f32 {
    let way = pn_drift(rate);
    let q = p + vec3f(0.0, 0.0, way.part);
    return pn_noise_at(vec3i(floor(q)) + vec3i(0, 0, way.cell), fract(q), seed);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let p = on_sphere(v.uv) * params.size;
    // Two layers that pass through each other change the shape as well as move it.
    let down = moving(p, params.speed, 1u);
    let up = moving(p * 1.3 + 4.0, -params.speed, 2u);
    let h = 0.5 + 0.45 * (up + down) + 0.06 * moving(p * 2.6, params.speed * 2.0, 3u);
    return vec4f(vec3f(clamp(h, 0.0, 1.0)), 1.0);
}
