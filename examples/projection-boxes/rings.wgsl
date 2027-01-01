// Rings that open from the middle of the picture.
// @param inner color = [1.0, 0.85, 0.6, 1] -- colour in the middle
// @param outer color = [0.5, 0.06, 0.9, 1] -- colour at the border
// @param count float = 4 1..20 -- rings between the middle and the border
// @param speed float = 0.5 -2..2 -- rings per second, below 0 inwards

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let r = length(v.uv * 2.0 - 1.0);
    let wave = fract(r * params.count - pn_drift(params.speed).part);
    let soft = fwidth(r) * params.count;
    let ring = smoothstep(0.0, 0.5, wave) * (1.0 - smoothstep(0.75 - soft, 0.75, wave));
    let color = mix(params.inner.rgb, params.outer.rgb, smoothstep(0.0, 1.0, r));
    return vec4f(color * (0.02 + 0.98 * ring), 1.0);
}
