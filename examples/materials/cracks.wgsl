// A crust with glowing cracks, for a sphere: three pictures of one pattern.
//   out   colour: dark rock, burnt red beside the cracks
//   out1  height: plates up, cracks down
//   out2  emission: the light in the cracks, black elsewhere
// The pattern is taken at the point on the sphere, so it has no seam and no pinched poles.
// @param plates float = 2.6 1..8 -- how many plates: higher is finer
// @param open float = 0.07 0.01..0.3 -- width of the cracks

struct Out {
    @location(0) colour: vec4f,
    @location(1) height: vec4f,
    @location(2) emission: vec4f,
}

// The point of a unit sphere at texture coordinates `uv`, as geo.primitive lays them.
fn on_sphere(uv: vec2f) -> vec3f {
    let around = uv.x * 6.2831853;
    let down = uv.y * 3.14159265;
    return vec3f(-sin(down) * sin(around), sin(down) * cos(around), cos(down));
}

fn cloud(p: vec3f, seed: u32) -> f32 {
    var sum = 0.0;
    var size = 0.5;
    var q = p;
    for (var i = 0u; i < 5u; i++) {
        sum += size * pn_noise(q, seed + i);
        q = q * 2.03 + 7.1;
        size *= 0.55;
    }
    return sum;
}

fn spot(cell: vec3f) -> vec3f {
    return cell + 0.1 + 0.8 * vec3f(pn_hash(vec3u(vec3i(cell) + 64))) / 4294967296.0;
}

// Distance from `p` to the nearest border between two plates (Voronoi cells).
fn border(p: vec3f) -> f32 {
    let cell = floor(p);
    var near = vec3f(0.0);
    var best = 1e9;
    for (var i = 0; i < 27; i++) {
        let s = spot(cell + vec3f(f32(i % 3), f32((i / 3) % 3), f32(i / 9)) - 1.0);
        let d = distance(s, p);
        if d < best {
            best = d;
            near = s;
        }
    }
    var edge = 1e9;
    for (var i = 0; i < 125; i++) {
        let s = spot(cell + vec3f(f32(i % 5), f32((i / 5) % 5), f32(i / 25)) - 2.0);
        let apart = s - near;
        let size = length(apart);
        if size > 1e-4 {
            edge = min(edge, dot(0.5 * (near + s) - p, apart / size));
        }
    }
    return edge;
}

@fragment
fn main(v: PnVertex) -> Out {
    let p = on_sphere(v.uv);
    let warp = vec3f(cloud(p * 3.0, 11u), cloud(p * 3.0, 23u), cloud(p * 3.0, 37u));
    let q = p * params.plates + warp * 0.55;
    let rough = cloud(p * 9.0, 51u);
    // Wide cracks between the plates, and thin ones across them in places.
    let wide = border(q) + 0.05 * rough;
    let thin = border(q * 2.3 + 5.0) + 0.05 * rough + 0.16 * smoothstep(-0.25, 0.2, cloud(p * 2.0, 61u));
    let open = params.open;
    let d = min(wide, thin * 0.8);
    let plate = smoothstep(0.2 * open, 3.0 * open, d);
    let heat = 1.0 - smoothstep(0.0, open, d);

    var out: Out;
    let rock = vec3f(0.055, 0.05, 0.05) * (1.0 + 1.3 * rough);
    out.colour = vec4f(mix(vec3f(0.1, 0.02, 0.008), rock, plate), 1.0);
    out.height = vec4f(vec3f(plate * (0.75 + 0.5 * rough)), 1.0);
    // Dark red at the rim, orange, then yellow in the middle.
    let glow = vec3f(2.6, 0.75 * heat, 0.16 * heat * heat) * heat * heat;
    out.emission = vec4f(glow, 1.0);
    return out;
}
