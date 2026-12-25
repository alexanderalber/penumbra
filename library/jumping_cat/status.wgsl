// The cat's state for channels, 2 texels: stop, seconds late there, 1 fading after a landing, 1 while
// the cat is in the picture; the middle of its body in the picture (0..1 from the top left), its
// speed on foot in shoulder heights a second, the stop's action or -1 under way.
//
// in0: move.wgsl's picture, in1: pose.wgsl's, in2: plan.wgsl's
//
// @param size float = 0.13 0.02..0.6 -- height of the cat's shoulders as a share of the picture's height
// @param picture_w float = 1920 1..16384 -- width of the picture in pixels
// @param picture_h float = 1080 1..16384 -- height of the picture in pixels

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let state = textureLoad(in0, vec2i(0, 7), 0);
    let shown = textureLoad(in0, vec2i(1, 7), 0).x;
    if (v.pos.x < 1.0) { return vec4f(state.xyz, shown); }
    let body = textureLoad(in1, vec2i(2, 4), 0);
    let across = params.size * params.picture_h / max(params.picture_w, 1.0);
    var act = -1.0;
    if (state.w < 0.5) { act = textureLoad(in2, vec2i(5, i32(state.x)), 0).w; }
    return vec4f(body.x * across, 1.0 - body.y * params.size, body.w, act);
}
