
// The built-in materials: no program, so both hooks are stubs and the branches on PN_PROGRAM fold
// away. A material program puts its own code and the same stubs for the hooks it leaves out, and a
// flat stub for the height map below (render/program.rs).
const PN_PROGRAM: bool = false;
fn pn_vertex(v: PnModelVertex) -> PnModelVertex { return v; }
fn pn_surface(s: PnSurfaceIn) -> PnSurface { return pn_material(s); }

// The material's height map, in the first of the slots a program has its pictures in.
@group(2) @binding(5) var height_map: texture_2d<f32>;

// The height at `uv`, 0 to 1: the picture's brightness, its own grey values where it was decoded
// from sRGB. `dx` and `dy` (uv's change per pixel) choose the mip.
fn height_at(uv: vec2f, dx: vec2f, dy: vec2f) -> f32 {
    let t = textureSampleGrad(height_map, samp, uv, dx, dy);
    var c = t.rgb;
    if (draw.maps.x & PN_HEIGHT_FROM_SRGB) != 0u {
        let a = clamp(t.a, 0.0, 1.0);
        let v = clamp(c / max(a, 1e-4), vec3f(0.0), vec3f(1.0));
        c = select(1.055 * pow(v, vec3f(1.0 / 2.4)) - 0.055, v * 12.92, v <= vec3f(0.0031308)) * a;
    }
    let h = dot(c, vec3f(0.2126, 0.7152, 0.0722));
    // Not a number compares false: 0.
    return select(0.0, min(h, 1.0), h > 0.0);
}

// The height's change to the next pixel across and down. The slope is measured in the picture, at
// every pixel anew, over one texel or one pixel, whichever is wider. Over less than a texel the
// filtered picture is made of flat facets, which the light would show.
fn pn_height_change(uv: vec2f, dx: vec2f, dy: vec2f) -> vec2f {
    let texel = 1.0 / vec2f(textureDimensions(height_map));
    let step = clamp(max(abs(dx), abs(dy)), min(texel, vec2f(0.5)), vec2f(0.5));
    // The picture repeats, and its opposite edges need not fit: the samples keep to the repeat the
    // pixel lies in, or a line of light would run along the border.
    let corner = floor(uv);
    let at = corner + clamp(uv - corner, step, 1.0 - step);
    let u = vec2f(0.5 * step.x, 0.0);
    let v = vec2f(0.0, 0.5 * step.y);
    let slope = vec2f(
        height_at(at + u, dx, dy) - height_at(at - u, dx, dy),
        height_at(at + v, dx, dy) - height_at(at - v, dx, dy),
    ) / step;
    return vec2f(dot(slope, dx), dot(slope, dy));
}
