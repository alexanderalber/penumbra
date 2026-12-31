// Stone slabs with joints: four pictures of one pattern.
//   out   colour
//   out1  height: slabs up, joints down, each slab a little higher or lower
//   out2  normal map: the fine grain, too small for the height map to move
//   out3  occlusion: joints get little light from all around
// @param across float = 7 1..20 -- slabs from left to right
// @param rows float = 8 1..20 -- rows of slabs
// @param joint float = 0.02 0.005..0.15 -- width of a joint, as a share of a row
// @param grain float = 0.2 0..2 -- strength of the grain in the normal map

struct Out {
    @location(0) colour: vec4f,
    @location(1) height: vec4f,
    @location(2) normal: vec4f,
    @location(3) occlusion: vec4f,
}

fn grey(x: f32) -> vec4f {
    return vec4f(vec3f(x), 1.0);
}

fn cloud(p: vec2f, seed: u32) -> f32 {
    var sum = 0.0;
    var size = 0.5;
    var q = p;
    for (var i = 0u; i < 5u; i++) {
        sum += size * pn_noise(vec3f(q, 0.5), seed + i);
        q = q * 2.07 + 3.7;
        size *= 0.55;
    }
    return sum;
}

fn grain(p: vec2f) -> f32 {
    return cloud(p * 9.0, 70u) + 0.12 * pn_noise(vec3f(p * 60.0, 0.5), 90u);
}

@fragment
fn main(v: PnVertex) -> Out {
    // One unit is the height of a row; `wide` is the length of a slab.
    let aspect = pn.resolution.x / pn.resolution.y;
    let p = vec2f(v.uv.x * aspect, v.uv.y) * params.rows;
    let wide = params.rows * aspect / params.across;
    let wavy = p + 0.035 * vec2f(cloud(p * 1.7, 20u), cloud(p * 1.7, 30u));
    let row = floor(wavy.y);
    // Every row starts somewhere else.
    let start = f32(pn_hash(vec3u(u32(row + 64.0), 7u, 1u)).x) / 4294967296.0;
    let along = wavy.x / wide + start;
    let slab = floor(along);
    let id = pn_hash(vec3u(u32(row + 64.0), u32(slab + 64.0), 5u));
    let own = vec3f(id) / 4294967296.0;

    // Distance to the nearest joint, with rounded corners and chipped edges.
    let half = vec2f(0.5 * wide, 0.5);
    let at = vec2f((fract(along) - 0.5) * wide, fract(wavy.y) - 0.5);
    let round = 0.08;
    let d = abs(at) - half + params.joint + round;
    let inside = round - length(max(d, vec2f(0.0))) - min(max(d.x, d.y), 0.0) + 0.04 * cloud(p * 4.0, 40u);
    let face = smoothstep(-0.01, 0.1, inside);
    let worn = cloud(p * 1.3 + own.xy * 9.0, 50u);

    // Fine grain as a normal map: green points up in the picture, as in glTF.
    let e = 0.012;
    let g = grain(p);
    let slope = vec2f(grain(p + vec2f(e, 0.0)) - g, grain(p + vec2f(0.0, e)) - g) / e * 0.1 * params.grain;
    let n = normalize(vec3f(-slope.x, slope.y, 1.0));

    let stone = mix(vec3f(0.11, 0.11, 0.115), vec3f(0.23, 0.21, 0.185), own.x) * (1.0 + 0.7 * worn + 0.35 * g);
    let mortar = vec3f(0.045, 0.038, 0.032);

    var out: Out;
    out.colour = vec4f(mix(mortar, stone, face), 1.0);
    out.height = grey(face * (0.72 + 0.2 * own.y + 0.16 * worn));
    out.normal = vec4f(n * 0.5 + 0.5, 1.0);
    out.occlusion = grey(mix(0.12, 1.0, smoothstep(-0.02, 0.14, inside)));
    return out;
}
