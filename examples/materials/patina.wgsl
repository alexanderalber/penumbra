// Copper under verdigris, for a sphere: four pictures of one pattern.
//   out   colour: copper, brown where it tarnishes, green verdigris
//   out1  height: verdigris lies on the copper as a thin crust
//   out2  roughness: copper smooth, verdigris matte
//   out3  metallic: 1 on bare copper, 0 on verdigris
// The pattern is taken at the point on the sphere, so it has no seam and no pinched poles.
// @param cover float = 0.4 0..1 -- how much of the copper the verdigris covers
// @param scale float = 1.6 0.5..6 -- size of the patches: higher is finer
// @param polish float = 0.14 0.03..0.6 -- roughness of the bare copper

struct Out {
    @location(0) colour: vec4f,
    @location(1) height: vec4f,
    @location(2) roughness: vec4f,
    @location(3) metallic: vec4f,
}

fn grey(x: f32) -> vec4f {
    return vec4f(vec3f(x), 1.0);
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
    for (var i = 0u; i < 6u; i++) {
        sum += size * pn_noise(q, seed + i);
        q = q * 2.03 + 7.1;
        size *= 0.55;
    }
    return sum;
}

@fragment
fn main(v: PnVertex) -> Out {
    let p = on_sphere(v.uv);
    let warp = vec3f(cloud(p * 2.0, 11u), cloud(p * 2.0, 23u), cloud(p * 2.0, 37u));
    // Verdigris gathers where water stands: more on top, in runs down the sides.
    let runs = pn_noise(vec3f(p.xy * 5.0, p.z * 0.7), 5u);
    let field = cloud(p * params.scale + warp * 0.8, 1u) + 0.12 * runs + 0.16 * p.z + (params.cover - 0.5) * 1.2;
    let green = smoothstep(0.0, 0.05, field);
    let tarnish = smoothstep(-0.09, 0.0, field);
    let grain = 0.5 + 0.5 * cloud(p * 14.0, 51u);

    let bare = vec3f(0.95, 0.64, 0.54);
    let brown = vec3f(0.34, 0.15, 0.09);
    let verdigris = mix(vec3f(0.06, 0.3, 0.25), vec3f(0.36, 0.68, 0.55), smoothstep(0.3, 0.75, grain));
    let colour = mix(mix(bare, brown, tarnish * 0.7), verdigris, green);

    var out: Out;
    out.colour = vec4f(colour, 1.0);
    out.height = grey(green * (0.45 + 0.55 * grain));
    out.roughness = grey(mix(params.polish + 0.25 * tarnish + 0.06 * grain, 0.9, green));
    out.metallic = grey(1.0 - green);
    return out;
}
