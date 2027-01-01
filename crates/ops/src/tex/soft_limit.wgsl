
// ---- soft limit, appended to the shaders that use it ----

// `x` between `lo` and `hi`: as it is up to the knee, above it bends towards `hi` and never
// passes it; below `lo` it stops hard. `soft` is the share of the range, from `hi` down, that
// bends; 0 stops hard at `hi` too. The bend, hi - room * exp(-t) with t the way past the knee in
// units of the room left there, starts with slope 1, so there is no kink.
//
// Per channel, as a clamp: a colour far too bright drifts towards white, as light does in a
// camera. Scaling the whole colour instead keeps its hue, but then everything past the knee has
// the one brightness: a lamp turns into a flat disc.
fn soft_limit(x: vec4f, lo: f32, hi: f32, soft: f32) -> vec4f {
    let room = clamp(soft, 0.0, 1.0) * (hi - lo);
    if (room <= 1e-6) {
        return clamp(x, vec4f(lo), vec4f(hi));
    }
    let knee = hi - room;
    // Bounded, so that infinity stays a number on the way.
    let t = clamp((x - knee) / room, vec4f(0.0), vec4f(64.0));
    return clamp(select(x, knee + room * (1.0 - exp(-t)), x > vec4f(knee)), vec4f(lo), vec4f(hi));
}
