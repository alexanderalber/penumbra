
// The built-in materials: no program, so both hooks are stubs and the branches on PN_PROGRAM fold
// away. A material program puts its own code and the same stubs for the hooks it leaves out, and a
// stub for the maps below (render/program.rs): it has pictures of its own in their slots, and
// height maps move no program's vertices.
const PN_PROGRAM: bool = false;
fn pn_vertex(v: PnModelVertex) -> PnModelVertex { return v; }
fn pn_surface(s: PnSurfaceIn) -> PnSurface { return pn_material(s); }

// The material's height map, in the first of the slots a program has its pictures in.
@group(2) @binding(5) var height_map: texture_2d<f32>;
// The sampler of the surfaces' textures, for the vertex stage.
@group(2) @binding(9) var height_samp: sampler;

// The other maps; their pictures' mip chains hold the values the material reads (render/mips.rs).
@group(2) @binding(6) var normal_map: texture_2d<f32>;
@group(2) @binding(7) var occlusion_map: texture_2d<f32>;
@group(2) @binding(8) var emit_map: texture_2d<f32>;
@group(2) @binding(11) var roughness_map: texture_2d<f32>;
@group(2) @binding(12) var metallic_map: texture_2d<f32>;

// The texel of map `which` (one of the PN_..._MAP bits) at `uv`, in tile `tile` where the pictures
// are sheets; `dx` and `dy` (uv's change per pixel) choose the mip.
fn pn_map(which: u32, tile: u32, uv: vec2f, dx: vec2f, dy: vec2f) -> vec4f {
    switch which {
        case PN_NORMAL_MAP: {
            let s = pn_in_tile(tile, uv, dx, dy, vec2f(textureDimensions(normal_map)));
            return textureSampleGrad(normal_map, samp, s.uv, s.dx, s.dy);
        }
        case PN_OCCLUSION_MAP: {
            let s = pn_in_tile(tile, uv, dx, dy, vec2f(textureDimensions(occlusion_map)));
            return textureSampleGrad(occlusion_map, samp, s.uv, s.dx, s.dy);
        }
        case PN_EMIT_MAP: {
            let s = pn_in_tile(tile, uv, dx, dy, vec2f(textureDimensions(emit_map)));
            return textureSampleGrad(emit_map, samp, s.uv, s.dx, s.dy);
        }
        case PN_ROUGHNESS_MAP: {
            let s = pn_in_tile(tile, uv, dx, dy, vec2f(textureDimensions(roughness_map)));
            return textureSampleGrad(roughness_map, samp, s.uv, s.dx, s.dy);
        }
        case PN_METALLIC_MAP: {
            let s = pn_in_tile(tile, uv, dx, dy, vec2f(textureDimensions(metallic_map)));
            return textureSampleGrad(metallic_map, samp, s.uv, s.dx, s.dy);
        }
        default: { return vec4f(0.0); }
    }
}

// The height at `uv` (in tile `tile` of a sheet), 0 to 1; `dx` and `dy` (uv's change per pixel) choose the mip.
fn height_at(tile: u32, uv: vec2f, dx: vec2f, dy: vec2f) -> f32 {
    let s = pn_in_tile(tile, uv, dx, dy, vec2f(textureDimensions(height_map)));
    return height_of(textureSampleGrad(height_map, samp, s.uv, s.dx, s.dy));
}

// The height a texel stands for, 0 to 1: its brightness, its own grey value where the picture was
// decoded from sRGB.
fn height_of(t: vec4f) -> f32 {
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
fn pn_height_change(tile: u32, uv: vec2f, dx: vec2f, dy: vec2f) -> vec2f {
    let texel = pn_grid() / vec2f(textureDimensions(height_map));
    let step = clamp(max(abs(dx), abs(dy)), min(texel, vec2f(0.5)), vec2f(0.5));
    // The picture repeats, and its opposite edges need not fit: the samples keep to the repeat the
    // pixel lies in, or a line of light would run along the border.
    let corner = floor(uv);
    let at = corner + clamp(uv - corner, step, 1.0 - step);
    let u = vec2f(0.5 * step.x, 0.0);
    let v = vec2f(0.0, 0.5 * step.y);
    let slope = vec2f(
        height_at(tile, at + u, dx, dy) - height_at(tile, at - u, dx, dy),
        height_at(tile, at + v, dx, dy) - height_at(tile, at - v, dx, dy),
    ) / step;
    return vec2f(dot(slope, dx), dot(slope, dy));
}

// How far a vertex moves along its direction, in the model's units. `at`: where in the picture its
// height is read; `step`: how far its neighbours lie from there. Of a picture finer than that only
// the mean between the vertices is taken: single texels would jump in and out as they move. In
// tile `tile` where the picture is a sheet.
fn moved_height(tile: u32, at: vec2f, step: vec2f) -> f32 {
    if draw.maps.y != 0u {
        return moved_height_in_tile(tile, at, step);
    }
    let size = vec2f(textureDimensions(height_map));
    let texels = step * size;
    let mip = clamp(log2(max(max(texels.x, texels.y), 1.0)), 0.0, 16.0);
    // Where the surface shows one repeat of the picture, its border does not mix with the
    // opposite one.
    let half = min(0.5 * exp2(ceil(mip)) / size, vec2f(0.5));
    let corner = floor(at);
    let inside = corner + clamp(at - corner, half, 1.0 - half);
    let one = (vec2u(draw.maps.x) & vec2u(PN_ONE_REPEAT_X, PN_ONE_REPEAT_Y)) != vec2u(0u);
    let t = textureSampleLevel(height_map, height_samp, select(at, inside, one), mip);
    return draw.relief.x * (height_of(t) - draw.relief.y);
}

fn moved_height_in_tile(tile: u32, at: vec2f, step: vec2f) -> f32 {
    let size = vec2f(textureDimensions(height_map));
    let texels = step * size / pn_grid();
    let mip = clamp(log2(max(max(texels.x, texels.y), 1.0)), 0.0, pn_last_level(size / pn_grid()));
    let uv = pn_tile_uv(tile, at - floor(at), size, ceil(mip), vec2f(0.0));
    let t = textureSampleLevel(height_map, height_samp, uv, mip);
    return draw.relief.x * (height_of(t) - draw.relief.y);
}

// The vertices of a finer copy of the model, moved by the height map. All vertices at one position
// have the same `along`, `at` and `step`, so the surface stays closed.
@vertex
fn vs_moved(
    @location(0) p: vec3f,
    @location(1) n: vec3f,
    @location(2) uv: vec2f,
    @location(3) along: vec3f,
    @location(4) at: vec2f,
    @location(5) step: vec2f,
    @builtin(instance_index) i: u32,
) -> VOut {
    let h = moved_height(pn_copy_tile(i, i), at, step);
    var o = place(p + along * h, n, uv, i);
    // The relief is what the height does along the vertex's own normal. At a hard edge the vertices
    // move another way, along the mean of the faces' normals: what that adds belongs to the surface
    // the relief lies on.
    let own = select(vec3f(0.0), n / length(n), length(n) > 1e-12);
    let aside = along - own;
    let hard = dot(aside, aside) > 4e-4;
    o.own = p + select(vec3f(0.0), aside * h, hard);
    o.edge = vec4f(place(o.own, n, uv, i).world, select(0.0, 1.0, hard));
    return o;
}
