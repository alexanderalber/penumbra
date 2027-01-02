// in0 on the left half, in1 on the right half, in2 (the captions) over both.
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let u = v.uv.x * 2.0;
    let left = textureSampleLevel(in0, pn_clamp, vec2f(u, v.uv.y), 0.0).rgb;
    let right = textureSampleLevel(in1, pn_clamp, vec2f(u - 1.0, v.uv.y), 0.0).rgb;
    let line = smoothstep(0.0015, 0.0005, abs(v.uv.x - 0.5));
    let words = textureSampleLevel(in2, pn_clamp, v.uv, 0.0);
    let base = mix(select(left, right, u > 1.0), vec3f(0.35), line);
    return vec4f(base * (1.0 - words.a) + words.rgb, 1.0);
}
