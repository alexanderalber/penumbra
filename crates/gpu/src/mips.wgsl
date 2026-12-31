// One mip of a texture the render samples (render/mips.rs): the level above, halved. A bilinear
// sample in the middle of each new texel averages the 2x2 texels under it; where a side is odd
// the last texel is left a little short. Premultiplied, so colour and alpha average alike.

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var samp: sampler;

struct V {
    @builtin(position) pos: vec4f,
    @location(0) uv: vec2f,
};

@vertex
fn vs(@builtin(vertex_index) i: u32) -> V {
    let x = f32((i << 1u) & 2u);
    let y = f32(i & 2u);
    var v: V;
    v.pos = vec4f(x * 2.0 - 1.0, 1.0 - y * 2.0, 0.0, 1.0);
    v.uv = vec2f(x, y);
    return v;
}

// A chain's first level for a picture decoded from sRGB whose file holds numbers, such as a normal
// map: each texel's own values as the file has them, straight. Undone here, before the levels
// average, since a mean taken in linear light leans to the bright side: seen from afar a normal map
// would tilt the surface.
@fragment
fn fs_own(v: V) -> @location(0) vec4f {
    let t = textureLoad(src, vec2i(v.pos.xy), 0);
    let l = clamp(t.rgb / max(t.a, 1e-4), vec3f(0.0), vec3f(1.0));
    let own = select(1.055 * pow(max(l, vec3f(1e-6)), vec3f(1.0 / 2.4)) - 0.055, l * 12.92, l <= vec3f(0.0031308));
    return vec4f(own, 1.0);
}

@fragment
fn fs(v: V) -> @location(0) vec4f {
    return textureSampleLevel(src, samp, v.uv, 0.0);
}
