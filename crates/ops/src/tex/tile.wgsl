// tex.tile: the input repeated `repeat` times across and down at the input's resolution, every
// other copy mirrored if asked; `offset` shifts the pattern (in tiles). With `overlap`, the
// copies keep their distance and grow around their centres, and where two lie on each other one
// fades into the other.

// Copy `k` of the grid at `s` (0 to 1 across it).
fn copy_at(k: vec2f, s: vec2f) -> vec4f {
    var p = s;
    if (params.mirror != 0u) {
        let odd = k - 2.0 * floor(k * 0.5);
        p = mix(s, 1.0 - s, odd);
    }
    return textureSampleLevel(in0, pn_clamp, p, 0.0);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let uv = v.uv * params.repeat + params.offset;
    let overlap = clamp(params.overlap, 0.0, 0.5);
    if (overlap > 0.0) {
        // A tile shows all of a copy but half an overlap on either side.
        let k = floor(uv);
        let s = (uv - k) * (1.0 - overlap) + 0.5 * overlap;
        // The nearer neighbour on each axis, and the place in it.
        let side = select(vec2f(1.0), vec2f(-1.0), s < vec2f(0.5));
        let t = s - side * (1.0 - overlap);
        // The copy's share: half at the tile's edge, where the neighbour's is the same function of
        // its own place. smoothstep(x) + smoothstep(1 - x) is 1, so nothing gets darker.
        let own = smoothstep(vec2f(0.0), vec2f(overlap), min(s, 1.0 - s));
        let here = mix(copy_at(k + vec2f(side.x, 0.0), vec2f(t.x, s.y)), copy_at(k, s), own.x);
        let there = mix(copy_at(k + side, t), copy_at(k + vec2f(0.0, side.y), vec2f(s.x, t.y)), own.x);
        return mix(there, here, own.y);
    }
    if (params.mirror != 0u) {
        return textureSampleLevel(in0, pn_mirror, uv, 0.0);
    }
    return textureSampleLevel(in0, pn_repeat, uv, 0.0);
}
