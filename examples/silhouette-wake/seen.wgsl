// Only a patch of white should leave a mark.
// The corners are too far apart for one floor speck to win three votes.
// @param threshold float = 0.5 0..1 -- mask value from which a pixel counts as the person
// @param sweep float = 60 0..120 -- widest gap in pixels a fast arm may leave between two frames. Such gaps are filled, so its wake has no comb. 0 turns this off

fn vote(uv: vec2f) -> f32 {
    return step(params.threshold, textureSampleLevel(in0, pn_clamp, uv, 0.0).r);
}

// Compare the original times before using either pixel's correction.
// This keeps a sharp tear where the person crossed their own path.
fn change(p: vec2i, old: vec4f) -> f32 {
    let edge = vec2i(textureDimensions(in1)) - vec2i(1);
    let other = textureLoad(in1, clamp(p, vec2i(0), edge), 0);
    let dt = dot(other.rgb - old.rgb, vec3f(256.0, 1.0, 1.0));
    let weight = 1.0 - smoothstep(0.06, 0.14, abs(dt));
    return (dt + other.a - old.a) * weight * step(0.001, other.a);
}

// Pixels between two places looked at.
const STEP: f32 = 8.0;

// Seconds since the visit a pixel holds. Whole seconds and fractions are taken apart first:
// as one float the show time gets coarse within a day.
fn since(old: vec4f, now: PnDrift) -> f32 {
    return f32(now.cell - i32(old.r) * 256 - i32(old.g)) + (now.part - old.b);
}

// The same for a visit in the last few frames, else -1.
fn recent(old: vec4f, now: PnDrift) -> f32 {
    let age = since(old, now);
    return select(-1.0, age, old.a > 0.0 && age > 0.0 && age < 0.05);
}

// A fast hand lands beside its last place, and the wall in between is never covered.
// Look for the person now on one side of this pixel and their last place on the other.
// The answer says how many seconds ago the hand passed here, or -1 where none did.
fn passed(p: vec2i, now: PnDrift) -> f32 {
    let size = vec2i(textureDimensions(in1));
    let edge = size - vec2i(1);
    let scale = vec2f(textureDimensions(in0)) / vec2f(size);
    let steps = i32(params.sweep / STEP);
    var best = 2.0 * params.sweep;
    var ago = -1.0;
    for (var d = 0; d < 12; d++) {
        let turn = 6.2831853 * f32(d) / 12.0;
        let dir = vec2f(cos(turn), sin(turn));
        var ahead = 0.0;
        for (var i = 1; i <= steps; i++) {
            let q = clamp(p + vec2i(dir * STEP * f32(i)), vec2i(0), edge);
            if textureLoad(in0, vec2i(vec2f(q) * scale), 0).r >= params.threshold {
                // Only wall the person has just reached, at least 10 pixels deep.
                // The flickering edge of a leg that stands still is thinner and fills nothing.
                let deep = clamp(q + vec2i(dir * 10.0), vec2i(0), edge);
                if recent(textureLoad(in1, q, 0), now) < 0.0 && recent(textureLoad(in1, deep, 0), now) < 0.0
                    && textureLoad(in0, vec2i(vec2f(deep) * scale), 0).r >= params.threshold {
                    ahead = STEP * f32(i);
                }
                break;
            }
        }
        if ahead == 0.0 || ahead >= best { continue; }
        for (var i = 1; f32(i) * STEP + ahead <= min(params.sweep, best); i++) {
            let q = clamp(p - vec2i(dir * STEP * f32(i)), vec2i(0), edge);
            let old = textureLoad(in1, q, 0);
            let age = recent(old, now);
            if age > 0.0 && textureLoad(in0, vec2i(vec2f(q) * scale), 0).r < params.threshold {
                best = ahead + STEP * f32(i);
                ago = age * ahead / best;
                break;
            }
        }
    }
    return ago;
}

// The moment `ago` seconds before now: blocks of 256 seconds, whole seconds
// and the fraction. Kept apart, a late visit still lands on the right frame.
fn stamp(now: PnDrift, ago: f32) -> vec4f {
    let part = now.part - ago;
    let whole = max(now.cell + i32(floor(part)), 0);
    // Alpha holds a correction in seconds centred on 0.5.
    // Zero marks a pixel the person has never touched.
    return vec4f(f32(whole / 256), f32(whole % 256), fract(part), 0.5);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let a = pn.texel * 2.5;
    let b = vec2f(a.x, -a.y);
    let votes = vote(v.uv) + vote(v.uv + a) + vote(v.uv - a)
              + vote(v.uv + b) + vote(v.uv - b);
    let now = pn_drift(1.0);
    if votes >= 3.0 {
        return stamp(now, 0.0);
    }

    let p = vec2i(v.pos.xy);
    let old = textureLoad(in1, p, 0);
    let been = old.r + old.g + old.b > 0.0;
    let age = since(old, now);
    // Pixels the person has only just left keep their own time.
    if pn_time.frame > 1.0 && params.sweep > 0.0 && (!been || age > 0.15) {
        let ago = passed(p, now);
        if ago >= 0.0 { return stamp(now, ago); }
    }
    // A restart can leave the previous run in the feedback texture.
    if pn_time.frame <= 1.0 || !been || age < 0.0 {
        return vec4f(0.0);
    }

    // Give the trailing edge time to clear the neighbouring pixels.
    // Vary the distance so the camera's blocks do not survive as a grid.
    // Freeze the result before the next stripe passes at the default speed.
    if age > 0.05 && age < 0.36 {
        let r = 1 + i32(pn_time.frame) % 5;
        let x = vec2i(r, 0);
        let y = vec2i(0, r);
        let delta = change(p+x, old) + change(p-x, old)
                  + change(p+y, old) + change(p-y, old);
        return vec4f(old.rgb, clamp(old.a + 0.2 * delta, 0.01, 0.99));
    }
    return old;
}
