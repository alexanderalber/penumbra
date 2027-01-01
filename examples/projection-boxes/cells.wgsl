// A wall of small lights. Each one fades to a new brightness of its own again and again.
// @param color color = [0.1, 0.85, 0.75, 1] -- colour of most lights
// @param accent color = [1.0, 0.75, 0.35, 1] -- colour of every seventh or so
// @param count int = 7 1..40 -- lights along each side
// @param speed float = 1.2 0..8 -- new brightnesses per second

fn part_of(cell: vec2u, step: i32) -> f32 {
    return f32(pn_hash(vec3u(cell, bitcast<u32>(step))).x & 1023u) / 1023.0;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let at = v.uv * f32(params.count);
    let cell = vec2u(at);
    let p = abs(fract(at) - 0.5);
    let edge = fwidth(at.x);
    let inside = 1.0 - smoothstep(0.38 - edge, 0.38, max(p.x, p.y));
    let drift = pn_drift(params.speed);
    let now = part_of(cell, drift.cell);
    let next = part_of(cell, drift.cell + 1);
    let level = pow(mix(now, next, smoothstep(0.0, 1.0, drift.part)), 1.7);
    let other = part_of(cell, 90001) < 0.15;
    let color = select(params.color.rgb, params.accent.rgb, other);
    return vec4f(color * inside * (0.015 + level), 1.0);
}
