// Bands of colour around the ring and along the beams.
// @param count float = 12 1..40 -- bands
// @param a color = [1, 0.25, 0.05, 1]
// @param b color = [1, 0.85, 0.35, 1]
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let band = step(0.5, fract(v.uv.x * params.count));
    return vec4f(mix(params.a.rgb, params.b.rgb, band), 1.0);
}
