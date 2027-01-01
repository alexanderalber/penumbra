// tex.erode and tex.dilate with `shape` round: the minimum (erode) or maximum (dilate) over an
// ellipse, exact, per channel of the stored colour. An ellipse does not split into one pass
// across and one down. Instead `stage` 0 writes, for every pixel, the extreme of the `run` pixels
// from it to the right, and `stage` 1 covers each row of the ellipse with such runs. That reads
// about 6 pixels per row, where the ellipse pixel by pixel takes the square of the radius.
//
// The node sets `stage`, `radius` (clamped and free of NaN), `run` (at least 1) and `grow`.
// in0 is the picture, in1 the runs (the picture again when `run` is 1).

fn extreme(a: vec4f, b: vec4f) -> vec4f {
    return select(min(a, b), max(a, b), params.grow > 0.5);
}

// Where row or column `i` of `n` is read under `extend`; -1 for nothing there (zero).
fn place(i: i32, n: i32) -> i32 {
    if (params.extend == extend_zero) {
        return select(-1, i, i >= 0 && i < n);
    }
    if (params.extend == extend_repeat) {
        return ((i % n) + n) % n;
    }
    if (params.extend == extend_mirror) {
        let t = ((i % (2 * n)) + 2 * n) % (2 * n);
        return select(t, 2 * n - 1 - t, t >= n);
    }
    return clamp(i, 0, n - 1);
}

fn pixel(x: i32, y: i32, w: i32) -> vec4f {
    let i = place(x, w);
    if (i < 0) {
        return vec4f(0.0);
    }
    return textureLoad(in0, vec2i(i, y), 0);
}

// The extreme of row `y` (inside the picture) from `half` pixels left of `x` to `half` right of
// it. A fraction takes the outermost pixels in by that much.
fn row(x: i32, y: i32, half: f32, w: i32) -> vec4f {
    let n = i32(floor(half));
    let wraps = params.extend == extend_repeat;
    var a = x - n;
    var b = x + n;
    let outside = params.extend == extend_zero && (a < 0 || b >= w);
    // Held or mirrored, the pixels beyond an edge are ones the row holds anyway.
    if (!wraps) {
        a = max(a, 0);
        b = min(b, w - 1);
    } else if (b - a >= w) {
        a = 0;
        b = w - 1;
    }
    let run = params.run;
    var m: vec4f;
    if (b - a + 1 >= run) {
        // Runs side by side, the last one pushed back to end at `b`.
        let last = b + 1 - run;
        m = textureLoad(in1, vec2i(select(last, place(last, w), wraps), y), 0);
        for (var i = a; i < last; i += run) {
            m = extreme(m, textureLoad(in1, vec2i(select(i, place(i, w), wraps), y), 0));
        }
    } else {
        m = pixel(a, y, w);
        for (var i = a + 1; i <= b; i += 1) {
            m = extreme(m, pixel(i, y, w));
        }
    }
    if (outside) {
        m = extreme(m, vec4f(0.0));
    }
    let part = half - f32(n);
    if (part > 0.0) {
        let more = extreme(pixel(x - n - 1, y, w), pixel(x + n + 1, y, w));
        m = mix(m, extreme(m, more), part);
    }
    return m;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let at = vec2i(v.pos.xy);
    let size = vec2i(textureDimensions(in0));
    if (params.stage == 0) {
        // Beyond the right edge the last pixel again: only whole runs inside are read, unless
        // the picture repeats.
        var m = textureLoad(in0, at, 0);
        for (var i = 1; i < params.run; i += 1) {
            let x = select(min(at.x + i, size.x - 1), (at.x + i) % size.x, params.extend == extend_repeat);
            m = extreme(m, textureLoad(in0, vec2i(x, at.y), 0));
        }
        return m;
    }
    // The ellipse reaches half a pixel past the centres of its outermost pixels, so size 1 and 2
    // are round too.
    let reach = params.radius + 0.5;
    var m = row(at.x, at.y, params.radius.x, size.x);
    for (var k = 1; k <= i32(ceil(params.radius.y)); k += 1) {
        let d = f32(k) / reach.y;
        let half = max(reach.x * sqrt(max(1.0 - d * d, 0.0)) - 0.5, 0.0);
        var both = m;
        for (var side = -1; side <= 1; side += 2) {
            let y = place(at.y + side * k, size.y);
            if (y < 0) {
                both = extreme(both, vec4f(0.0));
            } else {
                both = extreme(both, row(at.x, y, half, size.x));
            }
        }
        // A fraction down takes the outermost row in by that much.
        m = mix(m, both, min(params.radius.y - f32(k - 1), 1.0));
    }
    return m;
}
