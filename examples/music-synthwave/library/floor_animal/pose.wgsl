// The scales of four poses of floor_animal's horse, one after the other in the stride: the horse's
// size for the pose of the moment, 0 for the others. Render it 1 x 1, one node per four poses; the
// outputs out, out1, out2 and out3 belong to the poses first, first + 1, first + 2 and first + 3.
// in0: run.wgsl's `stride` picture: red how far through its stride the horse is, green its size.
// @param first int = 0 0..56 -- the first of the four poses this node's scales are for

// The number of poses (animal.py's POSES).
const POSES: f32 = 60.0;

struct Scales {
    @location(0) a: vec4f,
    @location(1) b: vec4f,
    @location(2) c: vec4f,
    @location(3) d: vec4f,
}

@fragment
fn main(v: PnVertex) -> Scales {
    let horse = textureLoad(in0, vec2i(0, 0), 0);
    let now = min(floor(fract(horse.r) * POSES), POSES - 1.0) - f32(params.first);
    let s = select(vec4f(0.0), vec4f(horse.g), abs(vec4f(now) - vec4f(0.0, 1.0, 2.0, 3.0)) < vec4f(0.5));
    return Scales(vec4f(s.xxx, 1.0), vec4f(s.yyy, 1.0), vec4f(s.zzz, 1.0), vec4f(s.www, 1.0));
}
