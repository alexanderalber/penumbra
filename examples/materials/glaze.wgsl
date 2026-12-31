// Glazed ceramic for a torus: three pictures of one pattern.
//   out   colour: white painting under a deep blue glaze, bare clay below
//   out1  height: raised beads and the thick edge of the glaze
//   out2  roughness: the glaze is smooth, the clay matte
// Every number of repeats around the ring and the tube is whole, so the pattern closes.
// @param petals int = 18 3..48 -- how often the painting repeats around the ring
// @param gloss float = 0.06 0.03..0.6 -- roughness of the glaze
// @param glaze color = [0.006, 0.03, 0.13, 1] -- colour of the glaze
// @param paint color = [0.75, 0.7, 0.58, 1] -- colour of the painting

struct Out {
    @location(0) colour: vec4f,
    @location(1) height: vec4f,
    @location(2) roughness: vec4f,
}

const TAU = 6.2831853;

fn grey(x: f32) -> vec4f {
    return vec4f(vec3f(x), 1.0);
}

@fragment
fn main(v: PnVertex) -> Out {
    // The angles around the ring and around its tube.
    let ring = v.uv.x * TAU;
    let tube = (0.5 - v.uv.y) * TAU;
    // A point on a torus of this shape, for noise without a seam.
    let q = vec3f(vec2f(cos(ring), sin(ring)) * (2.0 + cos(tube)), sin(tube));
    let wobble = pn_noise(q * 3.0, 3u);

    // Around the tube both ways: 0 on the ridge, 1 underneath. The ridge is at v = 0.25.
    let top = 2.0 * abs(fract(v.uv.y + 0.25) - 0.5);
    let cell = fract(v.uv.x * f32(params.petals)) - 0.5;
    let petal = 0.24 * cos(cell * 3.14159265);
    var paint = 0.0;
    // Petals from the ridge down both sides, a line around each, two rings below them.
    paint = max(paint, smoothstep(0.012, 0.0, abs(top - petal - 0.06) - 0.012));
    paint = max(paint, smoothstep(0.012, 0.0, top - petal + 0.03) * smoothstep(0.1, 0.112, top));
    paint = max(paint, smoothstep(0.008, 0.0, abs(top - 0.35) - 0.012));
    paint = max(paint, smoothstep(0.006, 0.0, abs(top - 0.39) - 0.005));
    let shade = 0.85 + 0.3 * wobble;

    // The glaze stops in a wavy line low on the tube.
    let edge = 0.47 + 0.03 * wobble + 0.015 * pn_noise(q * 9.0, 8u);
    let glazed = 1.0 - smoothstep(edge, edge + 0.012, top);
    let clay = vec3f(0.46, 0.2, 0.1) * (0.85 + 0.4 * pn_noise(q * 24.0, 9u));
    let blue = params.glaze.rgb * (1.0 + 0.8 * wobble);
    let colour = mix(clay, mix(blue, params.paint.rgb, paint * shade), glazed);

    // Beads along the ridge, one per petal: round on a ring 1.15 m wide with a tube of 0.36 m.
    let bead = length(vec2f(cell * 2.48 / f32(params.petals), top * 0.565));
    let beads = sqrt(max(0.0, 1.0 - pow(bead / 0.032, 2.0)));

    var out: Out;
    out.colour = vec4f(colour, 1.0);
    out.height = grey(0.3 * glazed + 0.7 * beads);
    out.roughness = grey(mix(0.85, params.gloss, glazed));
    return out;
}
