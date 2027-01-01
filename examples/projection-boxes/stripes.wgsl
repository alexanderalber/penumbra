// Slanted stripes that wander across the picture, from one colour at the top to another at the
// bottom.
// @param top color = [1.0, 0.34, 0.02, 1] -- colour at the top
// @param bottom color = [0.9, 0.01, 0.3, 1] -- colour at the bottom
// @param count float = 7 1..30 -- stripes across the picture
// @param slant float = 0.6 -2..2 -- how far they lean
// @param speed float = 0.4 -2..2 -- stripes per second

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let across = (v.uv.x + v.uv.y * params.slant) * params.count;
    let drift = pn_drift(params.speed);
    let at = across - drift.part;
    let stripe = i32(floor(at)) - drift.cell;
    let x = fract(at);
    // Each stripe has a width of its own.
    let wide = 0.3 + 0.45 * f32(pn_hash(vec3u(bitcast<u32>(stripe), 7u, 1u)).x & 255u) / 255.0;
    let soft = fwidth(across);
    let on = smoothstep(0.0, soft, x) * (1.0 - smoothstep(wide, wide + soft, x));
    let color = mix(params.top.rgb, params.bottom.rgb, v.uv.y);
    return vec4f(color * (0.012 + 0.988 * on), 1.0);
}
