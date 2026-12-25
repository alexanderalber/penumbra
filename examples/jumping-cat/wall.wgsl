// A dark wall with picture frames and one lit window. It stands in for a real wall: with a
// projector the frames hang there already and only the cats are projected.
//
// in0: `id` of the frames' tex.shapes, in1: `id` of the window's, in2: what is seen in the window
//
// @param wall color = [0.016, 0.018, 0.027, 1] -- colour of the wall
// @param frame color = [0.30, 0.17, 0.06, 1] -- colour of the picture frames
// @param lamp color = [1.0, 0.62, 0.24, 1] -- light in the window
// @param border float = 11 2..40 -- width of the frames in pixels

fn sat(v: f32) -> f32 { return clamp(v, 0.0, 1.0); }

// A small painting of rolling bands, other colours for each number.
fn painting(p: vec2f, own: f32) -> vec3f {
    let bend = 0.035 * sin(p.x * (7.0 + 5.0 * own) + own * 31.0) + 0.012 * sin(p.x * 23.0 + own * 9.0);
    let v = (p.y + bend) * 13.0 + own * 5.0;
    let band = floor(v);
    let edge = smoothstep(0.0, 0.05, fract(v));
    let tone = own + 0.09 * (band - 1.0 + edge);
    let hue = 0.5 + 0.5 * cos(6.2832 * (tone + vec3f(0.05, 0.38, 0.60)));
    return mix(vec3f(0.05, 0.045, 0.05), hue, 0.30) * (0.09 + 0.09 * fract(v));
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let size = vec2f(textureDimensions(in0));
    let at = vec2i(v.uv * size);
    let id = textureLoad(in0, at, 0);
    let wide = size.x / size.y;
    let p = vec2f(v.uv.x * wide, v.uv.y);
    let lit = textureLoad(in1, vec2i(v.uv * vec2f(textureDimensions(in1))), 0).a;

    // The wall, brighter round the window.
    let grain = pn_hash(vec3u(vec2u(v.pos.xy), 7u)).x >> 24u;
    var c = params.wall.rgb * (1.15 - 0.7 * length(v.uv - vec2f(0.5, 0.35))) * (0.97 + 0.06 * f32(grain) / 255.0);
    c += params.lamp.rgb * 0.10 * exp(-max(lit, 0.0) / 90.0);
    // The frames' shadow, then wood with a lit upper edge, then the picture.
    let d = id.a;
    let shade = textureLoad(in0, clamp(at - vec2i(0, 14), vec2i(0), vec2i(size) - 1), 0).a;
    c *= mix(0.45, 1.0, smoothstep(-6.0, 22.0, min(shade, d + 14.0)));
    let above = textureLoad(in0, clamp(at - vec2i(0, 3), vec2i(0), vec2i(size) - 1), 0).a;
    let wood = params.frame.rgb * (0.30 + 0.35 * sat((above - d) / 3.0) + 0.25 * smoothstep(0.0, -params.border, d));
    c = mix(c, wood, sat(0.5 - d));
    c = mix(c, painting(p, id.g), sat(0.5 - (d + params.border)));
    // The window and what passes behind the glass.
    let seen = textureSample(in2, pn_clamp, v.uv);
    var glow = params.lamp.rgb * (0.95 - 0.45 * v.uv.y) * (0.92 + 0.08 * sin(p.x * 95.0 + 1.5 * sin(p.x * 23.0)));
    glow = glow * (1.0 - seen.a) + seen.rgb;
    c = mix(c, glow, sat(0.5 - lit));
    return vec4f(c, 1.0);
}
