// The surroundings for light.environment: a dark studio as an equirectangular picture (twice as
// wide as high, its middle looks along +x). Metal shows nothing but its surroundings, so the
// bright panels here are what copper and gold reflect.
// @param window float = 6 0..20 -- brightness of the warm window behind the camera, on the left
// @param strips float = 5 0..20 -- brightness of the cool light strips on the right
// @param ceiling float = 1.5 0..10 -- brightness of the panel overhead

const PI = 3.14159265;

// 1 inside a panel at azimuth `at` and elevation `el`, `size` from the middle to the edges, all in
// radians, with soft edges.
fn panel(dir: vec2f, at: vec2f, size: vec2f) -> f32 {
    let across = atan2(sin(dir.x - at.x), cos(dir.x - at.x));
    let d = abs(vec2f(across, dir.y - at.y)) - size;
    return 1.0 - smoothstep(-0.02, 0.02, max(d.x, d.y));
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    // Azimuth (0 along +x, counter-clockwise seen from above) and elevation.
    let dir = vec2f((0.5 - v.uv.x) * 2.0 * PI, (0.5 - v.uv.y) * PI);
    // Walls: warm grey, darker towards the floor.
    var c = mix(vec3f(0.05, 0.045, 0.04), vec3f(0.3, 0.33, 0.4), smoothstep(-0.1, 1.2, dir.y));
    c = mix(c, vec3f(0.11, 0.085, 0.062), 1.0 - smoothstep(-0.12, 0.0, dir.y));
    // The window, left behind the camera, with a cross of bars.
    let at = vec2f(-0.72 * PI, 0.55);
    let bar = min(abs(dir.x - at.x), abs(dir.y - at.y));
    let window = panel(dir, at, vec2f(0.42, 0.36)) * mix(0.15, 1.0, smoothstep(0.015, 0.03, bar));
    c += params.window * window * vec3f(1.0, 0.86, 0.68);
    // Two strips on the right and one far behind the scene.
    let strips = panel(dir, vec2f(-0.2 * PI, 0.45), vec2f(0.07, 0.42))
        + panel(dir, vec2f(-0.1 * PI, 0.45), vec2f(0.05, 0.42))
        + 0.6 * panel(dir, vec2f(0.8 * PI, 0.4), vec2f(0.12, 0.3));
    c += params.strips * strips * vec3f(0.78, 0.89, 1.0);
    c += params.ceiling * smoothstep(1.2, 1.26, dir.y) * vec3f(0.95, 0.97, 1.0);
    return vec4f(c, 1.0);
}
