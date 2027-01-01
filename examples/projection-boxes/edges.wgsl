// Square frames that run from the border of the picture to its middle, and a bright line along the
// border itself with a light that runs round. The border shows at once whether a surface sits well.
// @param near color = [0.05, 0.75, 1.0, 1] -- colour at the border
// @param deep color = [0.12, 0.06, 0.75, 1] -- colour in the middle
// @param count float = 4 1..12 -- frames between the border and the middle
// @param speed float = 0.35 -2..2 -- frames per second, below 0 outwards
// @param line float = 0.035 0.005..0.2 -- width of the line along the border

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let p = v.uv * 2.0 - 1.0;
    // 0 at the border, 1 in the middle.
    let depth = 1.0 - max(abs(p.x), abs(p.y));
    let wave = fract(depth * params.count - pn_drift(params.speed).part);
    // A hard front and a tail that fades behind it.
    let soft = fwidth(depth) * params.count;
    let frame = wave * wave * wave * (1.0 - smoothstep(1.0 - soft * 1.5, 1.0, wave));
    let color = mix(params.near.rgb, params.deep.rgb, smoothstep(0.0, 0.85, depth));
    var light = color * (0.012 + 1.1 * frame);
    // The light that runs round the border, once in four seconds.
    let round = fract(atan2(p.y, p.x) / 6.2831853 - pn_cycle(0.25));
    let border = 1.0 - smoothstep(params.line, params.line + fwidth(depth) * 1.5, depth);
    light = mix(light, params.near.rgb * 0.8 + vec3f(0.9 * pow(round, 8.0)), border);
    return vec4f(light, 1.0);
}
