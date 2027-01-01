// tex.lookup with a `.cube` file: the straight colour goes through the file's 1D table (`curve`
// points per channel), then its 3D table (`cube` points per side); 0 is a table the file has not.
// in1 holds the entries of both one after the other, in rows of the texture from left to right.
// They are read one by one and blended here, so a GPU that does not filter 32-bit floats gives
// the same picture, and no entry ever mixes with one that only lies beside it in the texture.

// The sRGB curve both ways, carried on above 1 and mirrored below 0.
fn encode(c: vec3f) -> vec3f {
    let x = abs(c);
    return sign(c) * select(1.055 * pow(x, vec3f(1.0 / 2.4)) - 0.055, x * 12.92, x <= vec3f(0.0031308));
}

fn decode(c: vec3f) -> vec3f {
    let x = abs(c);
    return sign(c) * select(pow((x + 0.055) / 1.055, vec3f(2.4)), x / 12.92, x <= vec3f(0.04045));
}

fn entry(i: i32) -> vec3f {
    let w = i32(textureDimensions(in1).x);
    return textureLoad(in1, vec2i(i % w, i / w), 0).rgb;
}

// Where `c` lies in a table of `n` points, held at the ends. NaN lies at the start.
fn place(c: vec3f, low: vec3f, scale: vec3f, n: i32) -> vec3f {
    let p = (c - low) * scale;
    return min(select(vec3f(0.0), p, p > vec3f(0.0)), vec3f(f32(n - 1)));
}

fn curves(c: vec3f) -> vec3f {
    let p = place(c, params.curve_low, params.curve_scale, params.curve);
    let i = min(vec3i(p), vec3i(params.curve - 2));
    let a = vec3f(entry(i.r).r, entry(i.g).g, entry(i.b).b);
    let b = vec3f(entry(i.r + 1).r, entry(i.g + 1).g, entry(i.b + 1).b);
    return mix(a, b, p - vec3f(i));
}

// Tetrahedral: from the corner below, along the axis with the largest fraction, then the next,
// then the last. Greys run along one edge, so a neutral ramp takes no colour from its neighbours.
fn cubed(c: vec3f) -> vec3f {
    let n = params.cube;
    let p = place(c, params.cube_low, params.cube_scale, n);
    let i = min(vec3i(p), vec3i(n - 2));
    let f = p - vec3f(i);
    let above = step(f.gbr, f.rgb);
    let below = (1.0 - above).brg;
    let one = vec3i(min(above, below));
    let two = vec3i(max(above, below));
    let most = max(f.r, max(f.g, f.b));
    let least = min(f.r, min(f.g, f.b));
    let middle = max(min(f.r, f.g), min(max(f.r, f.g), f.b));
    let start = params.curve;
    let stride = vec3i(1, n, n * n);
    return entry(start + dot(i, stride)) * (1.0 - most)
        + entry(start + dot(i + one, stride)) * (most - middle)
        + entry(start + dot(i + two, stride)) * (middle - least)
        + entry(start + dot(i + vec3i(1), stride)) * least;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let src = pn_unpremultiply(pn_pixel(in0, v));
    var c = src.rgb;
    if (params.space == space_srgb) {
        c = encode(c);
    }
    if (params.curve > 0) {
        c = curves(c);
    }
    if (params.cube > 0) {
        c = cubed(c);
    }
    if (params.space == space_srgb) {
        c = decode(c);
    }
    // No more than a half float holds: a table may hold any number.
    return vec4f(clamp(c, vec3f(-65504.0), vec3f(65504.0)) * src.a, src.a);
}
