// Makes a clean mask look like a depth camera's: coarse pixels, frayed edges, stray pixels near
// the floor. in0 is the mask, white where the person is.
// @param ragged float = 0.3 0..1 -- frayed edges, as a depth camera's mask has them
// @param speckle float = 0.01 0..1 -- stray pixels near the floor, as depth cameras show them
// @param block float = 3 1..12 -- size of one depth camera pixel, in pixels of this picture: a Kinect's 512 pixels across a wider picture give steps along the outline

fn hash01(p: vec3u) -> f32 {
    return f32(pn_hash(p).x) / 4294967295.0;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    // The middle of the depth camera's pixel this one falls in.
    let b = max(params.block, 1.0);
    let cam = (floor(v.pos.xy / b) + 0.5) * b / pn.resolution;
    // The edge flickers: the mask is read a little beside the place, elsewhere every moment.
    let at = cam * vec2f(pn.resolution.x / pn.resolution.y, 1.0) * 90.0;
    let way = pn_drift(6.0);
    let cell = vec3i(vec2i(floor(at)), way.cell);
    let part = vec3f(fract(at), way.part);
    let off = vec2f(pn_noise_at(cell, part, 7u), pn_noise_at(cell, part, 8u)) * params.ragged * 0.012;
    var mask = textureSampleLevel(in0, pn_clamp, cam + off, 0.0).r;

    // Stray pixels near the floor, a new set every frame.
    let speck = vec3u(vec2u(v.pos.xy / 3.0), u32(pn_time.frame));
    if hash01(speck) < params.speckle * 0.02 * smoothstep(0.88, 1.0, v.uv.y) {
        mask = 1.0;
    }
    return vec4f(vec3f(mask), 1.0);
}
