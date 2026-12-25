// The solid cat for the styles poster and flat_line: what each pixel shows, for drawn.wgsl to draw.
//
// The shape is the one of cat.wgsl: everything down to `cat` is a copy, apart from the head and the
// collar of flat_line. A shader cannot take functions from another file, and with these styles in
// cat.wgsl the others would cost more. A change to the cat's shape belongs into both.
//
// Out, in 32 bits: x depth; y way to the outline, 0 on the cat; z part * 8 + place along it (see
// `part_at`); w for poster light and white fur, 12 bits each.
//
// in0: pose.wgsl's picture
//
// @param style choice(coat|silhouette|line|silhouette_line|poster|flat_line) = poster -- poster: the cat as it is; flat_line: a round head turned towards the audience; the others are drawn by cat.wgsl
// @param size float = 0.13 0.02..0.6 -- height of the cat's shoulders as a share of the picture's height
// @param outline float = 0.03 0.002..0.1 -- width of the contour as a share of the cat's shoulder height
// @param collar bool = true -- a collar with a bell, in flat_line

const PI: f32 = 3.14159265;

fn sat(v: f32) -> f32 { return clamp(v, 0.0, 1.0); }

fn at(row: i32, i: i32) -> vec4f { return textureLoad(in0, vec2i(i, row), 0); }

fn melt(a: f32, b: f32, k: f32) -> f32 {
    let h = max(k - abs(a - b), 0.0) / k;
    return min(a, b) - h * h * h * k / 6.0;
}

// Distance to a rounded cone, and where along it.
fn round_cone(p: vec3f, a: vec3f, b: vec3f, ra: f32, rb: f32) -> vec2f {
    let ba = b - a;
    let h = sat(dot(p - a, ba) / max(dot(ba, ba), 1e-8));
    return vec2f(length(p - a - ba * h) - mix(ra, rb, h), h);
}

fn cone(p: vec3f, i: i32) -> vec2f {
    let a = at(0, i);
    let b = at(1, i);
    return round_cone(p, a.xyz, b.xyz, a.w, b.w);
}

fn flat_cone(p: vec2f, i: i32) -> f32 {
    let a = at(0, i);
    let b = at(1, i);
    return round_cone(vec3f(p, 0.0), vec3f(a.xy, 0.0), vec3f(b.xy, 0.0), a.w, b.w).x;
}

// Distance from p to a curve from from_p to to_p, bent towards m, and where on it (0..1) that is.
fn curve(p: vec3f, from_p: vec3f, m: vec3f, to_p: vec3f) -> vec2f {
    let a = m - from_p;
    var b = from_p - 2.0 * m + to_p;
    if (dot(b, b) < 1e-5) { b = vec3f(0.0, 0.0032, 0.0); }
    let c = a * 2.0;
    let d = from_p - p;
    let kk = 1.0 / dot(b, b);
    let kx = kk * dot(a, b);
    let ky = kk * (2.0 * dot(a, a) + dot(d, b)) / 3.0;
    let kz = kk * dot(d, a);
    let q = ky - kx * kx;
    let r = kx * (2.0 * kx * kx - 3.0 * ky) + kz;
    var h = r * r + 4.0 * q * q * q;
    var t = 0.0;
    if (h >= 0.0) {
        h = sqrt(h);
        let x = (vec2f(h, -h) - r) * 0.5;
        let uv = sign(x) * pow(abs(x), vec2f(1.0 / 3.0));
        t = sat(uv.x + uv.y - kx);
    } else {
        let z = sqrt(-q);
        let v = acos(clamp(r / (q * z * 2.0), -1.0, 1.0)) / 3.0;
        let n = vec2f(cos(v), sin(v) * 1.7320508);
        let two = clamp(vec2f(n.x + n.x, -n.y - n.x) * z - kx, vec2f(0.0), vec2f(1.0));
        let d0 = d + (c + b * two.x) * two.x;
        let d1 = d + (c + b * two.y) * two.y;
        t = select(two.y, two.x, dot(d0, d0) < dot(d1, d1));
    }
    let to = d + (c + b * t) * t;
    return vec2f(length(to), t);
}

fn ball(p: vec3f, r: vec3f) -> f32 {
    let a = length(p / r);
    let d = a * (a - 1.0) / max(length(p / (r * r)), 1e-4);
    // Beside a very flat one that is far too short: at least the way to its box.
    return select(d, max(d, length(max(abs(p) - r, vec3f(0.0)))), a > 1.0);
}

// ---- Fur: rows of pointed locks, each lying over the next. `along` runs the way the fur lies, in
// cat heights, `turn` goes once round the part. 0 at a lock's root, 1 at its tip.
fn locks(along: f32, turn: f32, rows: f32, count: f32) -> f32 {
    let a = turn * count + 0.45 * sin(along * rows * 1.7);
    let zig = abs(fract(a) - 0.5) * 2.0;
    let v = fract(along * rows + 0.55 * zig + 0.22 * sin(turn * 4.0 * PI + 1.0));
    // No two alike.
    let own = 0.68 + 0.32 * sin(along * rows * 2.3 + a * 1.9);
    return own * v * (1.0 - smoothstep(0.50, 1.0, v));
}

// One long soft lock after the other: it rises slowly and falls off round its tip.
fn tuft(v: f32) -> f32 {
    let x = fract(v);
    let own = 0.7 + 0.3 * sin(floor(v) * 2.4 + 1.0);
    return own * x * x * (3.0 - 2.0 * x) * (1.0 - smoothstep(0.70, 1.0, x)) * 1.35;
}

// What every part of this pixel needs, read once.
var<private> f: vec3f;
var<private> u: vec3f;
var<private> s: vec3f;
var<private> skull: vec4f;
var<private> spine: vec3f;
var<private> twist: vec3f; // from the middle of the trunk to the chest: how much the back turns
var<private> beside: vec3f;
var<private> ahead: vec3f;
var<private> coat_a: vec4f; // fur, ruff, tail, trousers
var<private> coat_b: vec4f; // legs, build, ears, ear tufts
var<private> laid: f32;
var<private> fold: vec2f; // the ears, pushed forward by a paw: right, left
var<private> jaw: f32;
var<private> ground: vec4f; // the ledge it stands on: left, right, height, 1 while it does
// The parts near this pixel: legs 1 2 4 8, tail 16, trunk 32, neck 64, head 128.
var<private> parts: u32;

// Tufts stand out where the outline is; on the side that faces the audience the coat lies flat.
fn edge_on(way: vec3f) -> f32 { return 0.16 + 0.84 * smoothstep(0.9, 0.3, abs(way.z)); }

fn on(bit: u32) -> bool { return (parts & bit) != 0u; }

fn turn_of(way: vec3f, zero: vec3f, quarter: vec3f) -> f32 {
    return atan2(dot(way, quarter), dot(way, zero)) / (2.0 * PI);
}

// ---- The trunk: hips, a slim loin, ribs, chest. Distance, place along it, cosine from the back.
fn trunk_r(t: f32) -> f32 {
    return 0.186 - 0.020 * pow(sin(PI * min(t / 0.70, 1.0)), 2.0) + 0.018 * smoothstep(0.35, 0.8, t) - 0.034 * smoothstep(0.78, 1.0, t);
}

fn trunk_at(p: vec3f) -> vec3f {
    let a = at(0, 28);
    let b = at(1, 28);
    let m = at(2, 28);
    // A heavier build hangs lower and leaves the back where it was.
    let more = 0.186 * (coat_b.y - 1.0);
    let q = p + spine * more * 0.65;
    let c = curve(q, a.xyz, m.xyz, b.xyz);
    let w = 1.0 - c.y;
    let on_curve = w * w * a.xyz + 2.0 * w * c.y * m.xyz + c.y * c.y * b.xyz;
    let way = (q - on_curve) / max(c.x, 1e-4);
    let back = spine + twist * (2.0 * c.y - 1.0);
    let up = dot(way, back);
    // Deeper than wide.
    let flat_side = 0.022 * abs(dot(way, beside));
    var d = c.x - (trunk_r(c.y) + more * mix(0.85, 0.45, smoothstep(0.6, 1.0, c.y))) * a.w + flat_side;
    // The belly keeps to the straight way when the back arches.
    d = melt(d, cone(p, 33).x, 0.10);
    if (coat_a.x > 0.01 && d < 0.12) {
        let below = smoothstep(0.35, -0.75, up);
        let long = coat_a.x * (0.016 + 0.070 * below) * edge_on(way);
        d -= long * locks(-c.y * 0.8 + 0.25 * (1.0 - up), turn_of(way, back, beside), 9.0, 17.0);
    }
    return vec3f(d, c.y, up);
}

// The place along the whole tail of `t` on curve i: the first and the last one are longer.
fn tail_part(i: i32, t: f32) -> f32 {
    if (i == 0) { return 0.25 * t; }
    return (f32(i) + 0.5 + t * select(1.0, 1.5, i == 4)) / 6.0;
}

fn tail_at(p: vec3f) -> vec2f {
    var d = vec2f(1e3, 0.0);
    var lie = 0.0;
    for (var i = 0; i < 5; i++) {
        let a = at(0, 16 + i);
        let b = at(1, 16 + i);
        let c = curve(p, a.xyz, at(2, 16 + i).xyz, b.xyz);
        let e = c.x - mix(a.w, b.w, select(c.y, c.y * c.y, i == 4));
        if (e < d.x) {
            d = vec2f(e, tail_part(i, c.y));
            let m = at(2, 16 + i).xyz;
            let way = mix(m - a.xyz, b.xyz - m, c.y).xy;
            let from_p = p.xy - mix(mix(a.xy, m.xy, c.y), mix(m.xy, b.xy, c.y), c.y);
            // Which side of the tail this is, -1..1.
            lie = (way.x * from_p.y - way.y * from_p.x) / max(length(way) * c.x, 1e-4);
        }
    }
    if (coat_a.z > 0.2 && d.x < 0.12) {
        // Long hair that lies towards the tip: a soft swell with fine ends, no two alike.
        let s2 = abs(lie) * abs(lie);
        let v = d.y * 11.0 + 0.45 * lie + 0.8 * (1.0 - abs(lie)) + 0.35 * sin(d.y * 17.0);
        let full = coat_a.z * smoothstep(0.05, 0.4, d.y) * (1.0 - 0.6 * smoothstep(0.85, 1.0, d.y)) * s2;
        d.x -= full * (0.024 * tuft(v) + 0.012 * tuft(v * 2.7 + 0.6 * lie));
    }
    return d;
}

// How far the last place looked up lies from the crease between two parts of a leg.
var<private> seam: f32;

// Distance, and where along the leg: 0..1 upper, 1..2 lower, 2..3 foot, 3..4 toes.
fn leg_at(p: vec3f, i: i32) -> vec2f {
    let c = i * 4;
    var a = cone(p, c);
    let b = cone(p, c + 1);
    let k = select(0.07, 0.045, i > 1);
    if (coat_a.w > 0.01 && a.x < 0.12) {
        // Trousers behind the thigh, feathers behind the forearm.
        let e = at(0, c).xyz;
        let g = at(1, c).xyz;
        let way = p - e - (g - e) * a.y;
        let behind = sat(-dot(way, ahead) / max(length(way), 1e-3) + 0.25);
        let long = coat_a.w * behind * select(0.095, 0.030, i > 1);
        a.x -= long * edge_on(way / max(length(way), 1e-3)) * locks(a.y * 0.35, dot(way, beside) * 1.2, 8.0, 6.0) + long * 0.3;
    }
    let foot = cone(p, c + 2);
    let toes = cone(p, c + 3);
    let low = min(foot.x, toes.x);
    var place = a.y;
    if (b.x < a.x) { place = 1.0 + b.y; }
    if (low < min(a.x, b.x)) { place = select(3.0 + toes.y, 2.0 + foot.y, foot.x < toes.x); }
    seam = min(abs(a.x - b.x), abs(low - min(a.x, b.x)));
    return vec2f(melt(melt(a.x, b.x, k), melt(foot.x, toes.x, 0.012), 0.025), place);
}

fn neck_at(p: vec3f) -> f32 {
    let a = cone(p, 31);
    let b = cone(p, 32);
    var d = melt(a.x, b.x, 0.08);
    if (coat_a.y > 0.01 && d < 0.14) {
        let from_p = at(1, 32).xyz;
        let way = normalize(at(0, 31).xyz - from_p);
        let l = dot(p - from_p, way);
        let out = p - from_p - way * l;
        let turn = turn_of(out, normalize(cross(beside, way)), beside);
        d -= coat_a.y * (0.014 + 0.075 * edge_on(normalize(out)) * locks(l + 0.02, turn, 6.0, 12.0));
    }
    return d;
}

// ---- The head, in its own space: x to its left, y to the crown, z to the nose.
fn in_head(p: vec3f) -> vec3f {
    let q = p - skull.xyz;
    return vec3f(dot(q, s), dot(q, u), dot(q, f)) / skull.w;
}

struct Ear { d: f32, across: f32, high: f32, front: f32 }

fn ear_at(q0: vec3f) -> Ear {
    let q = vec3f(abs(q0.x), q0.yz);
    let long = 0.200 * coat_b.z;
    let base = vec3f(0.106, 0.074, -0.022);
    let bent = select(fold.x, fold.y, q0.x > 0.0);
    // Half way it stands forward, then it lies on the forehead.
    let over = vec3f(0.44 - 0.34 * abs(bent), cos(bent * 1.72), sin(bent * 1.72));
    let over_f = vec3f(0.45 * (1.0 - abs(bent)), -sin(bent * 1.72), cos(bent * 1.72));
    let way = normalize(mix(mix(vec3f(0.44, 1.0, 0.02), vec3f(0.95, 0.55, -0.75), laid), over, min(abs(bent) * 3.0, 1.0)));
    let face = normalize(mix(mix(vec3f(0.45, -0.10, 0.90), vec3f(0.55, -0.85, 0.10), laid), over_f, min(abs(bent) * 3.0, 1.0)));
    let normal = normalize(face - way * dot(face, way));
    let wide = cross(way, normal);
    let r = q - base;
    let h = dot(r, way) / long;
    let hh = clamp(h, 0.0, 1.0);
    // Broad at the base, narrowing to the tip.
    let half = 0.098 * (1.0 - 0.25 * abs(bent)) * pow(1.0 - hh, 0.72) * (0.65 + 0.35 * coat_b.z) * mix(0.70, 1.0, smoothstep(0.0, 0.32, hh)) + 0.004;
    let across = dot(r, wide) + 0.012 * hh;
    let n = dot(r, normal);
    // A shell that is hollow in front.
    let bowl = 0.032 * (1.0 - hh) * (1.0 - sat(across * across / (half * half)));
    let e = vec3f(max(abs(across) - half * 0.86, 0.0), max(abs(h - hh) * long, 0.0), max(abs(n + bowl) - 0.009, 0.0));
    var d = (length(e) - 0.010) * 0.8;
    if (coat_b.w > 0.01) {
        let tip = base + way * long * 0.93;
        d = min(d, round_cone(q, tip, tip + (way + vec3f(0.12, 0.0, -0.1)) * 0.075 * coat_b.w, 0.013, 0.001).x);
    }
    return Ear(d, across / half, h, n + bowl);
}

// The four fangs of the open mouth.
fn fangs(q: vec3f) -> f32 {
    return min(round_cone(q, vec3f(0.024, -0.088, 0.180), vec3f(0.023, -0.088 - 0.030 * jaw, 0.178), 0.007 * jaw, 0.001).x,
        round_cone(q, vec3f(0.019, -0.112 - 0.085 * jaw, 0.160), vec3f(0.019, -0.092 - 0.085 * jaw, 0.160), 0.005 * jaw, 0.001).x);
}

fn face_at(q0: vec3f) -> f32 {
    let q = vec3f(abs(q0.x), q0.yz);
    var d = ball(q - vec3f(0.0, 0.015, -0.015), vec3f(0.172, 0.150, 0.180));
    let r = q - vec3f(0.080, -0.048, 0.040);
    var cheek = length(r) - 0.104 - 0.014 * coat_a.y;
    if (coat_a.y > 0.01 && cheek < 0.1) {
        // Tufts that stand off the cheeks, backwards and down.
        let turn = atan2(r.y, -r.z + 0.4 * r.x) / (2.0 * PI);
        let way = (r.x * sign(q0.x) * s + r.y * u + r.z * f) / max(length(r), 1e-3);
        let off = smoothstep(0.0, 0.10, -r.z + 0.7 * r.x - 0.2 * r.y);
        cheek -= coat_a.y * off * (0.012 + 0.034 * edge_on(way) * locks(length(r.xy) * 0.6 - r.z * 0.5, turn, 8.0, 9.0));
    }
    d = melt(d, cheek, 0.07);
    d = melt(d, round_cone(q, vec3f(0.0, 0.040, 0.118), vec3f(0.0, -0.028, 0.190), 0.056, 0.030).x, 0.06);
    d = melt(d, length(q - vec3f(0.032, -0.066, 0.160)) - 0.046, 0.035);
    d = melt(d, ball(q - vec3f(0.0, -0.112 - 0.100 * jaw, 0.135 - 0.050 * jaw), vec3f(0.050, 0.036, 0.050)), 0.030);
    // Eye sockets.
    d += 0.010 * smoothstep(0.055, 0.0, length(q - vec3f(0.080, 0.018, 0.140)));
    if (jaw > 0.01) {
        d = melt(d, round_cone(q, vec3f(0.050, -0.080, 0.050), vec3f(0.018, -0.108 - 0.100 * jaw, 0.120 - 0.050 * jaw), 0.050, 0.034).x, 0.030);
        d = max(d, -mouth_at(q));
        // The fangs.
        d = min(d, fangs(q));
        d = min(d, ball(q - vec3f(0.0, -0.112 - 0.075 * jaw, 0.125), vec3f(0.028, 0.014 * jaw + 0.001, 0.060)));
    }
    return d;
}

// The head of flat_line: a ball with ears.
fn dome_at(q: vec3f) -> f32 { return ball(q, vec3f(0.212, 0.168, 0.185)); }

fn head_at(p: vec3f) -> f32 {
    let q = in_head(p);
    if (params.style == style_flat_line) { return min(dome_at(q), ear_at(q).d) * skull.w; }
    return melt(face_at(q), ear_at(q).d, 0.050) * skull.w;
}

// The head turns further towards the audience than the cat's own does, as in a drawing: both eyes
// show even when it looks along the wall.
fn turn_head() {
    let a = atan2(f.x, f.z + 1e-5);
    let b = -sign(a) * 0.58 * min(abs(a), PI - abs(a));
    let c = cos(b);
    let k = sin(b);
    f = vec3f(f.x * c + f.z * k, f.y, f.z * c - f.x * k);
    u = vec3f(u.x * c + u.z * k, u.y, u.z * c - u.x * k);
    s = vec3f(s.x * c + s.z * k, s.y, s.z * c - s.x * k);
}

// ---- The collar: a ring round the neck and the bell that hangs from it.
fn collar_mid() -> vec3f { return mix(at(0, 31).xyz, at(1, 32).xyz, 0.50); }
fn collar_way() -> vec3f { return normalize(at(1, 32).xyz - at(0, 31).xyz + vec3f(0.0, 1e-4, 0.0)); }
fn collar_wide() -> f32 { return mix(at(0, 31).w, at(1, 32).w, 0.50) + 0.012; }

fn bell_at() -> vec3f {
    let w = collar_way();
    var hang = f * 0.8 + ahead * 0.5 + vec3f(0.0, -0.35, 0.25);
    hang = normalize(hang - w * dot(hang, w));
    return collar_mid() + hang * (collar_wide() + 0.030) - vec3f(0.0, 0.030, 0.0);
}

// Distance to the ring (x) and to the bell (y).
fn collar_at(p: vec3f) -> vec2f {
    let w = collar_way();
    let q = p - collar_mid();
    let h = dot(q, w);
    let r = length(q - w * h) - collar_wide();
    return vec2f(length(vec2f(max(abs(h) - 0.022, 0.0), r)) - 0.012, distance(p, bell_at()) - 0.044);
}

fn has_collar() -> bool { return params.collar != 0u && params.style == style_flat_line && on(64u); }

fn cat(p: vec3f) -> f32 {
    var legs = 1e3;
    for (var i = 0; i < 4; i++) {
        if (on(1u << u32(i))) { legs = min(legs, leg_at(p, i).x); }
    }
    var d = 1e3;
    if (on(32u)) { d = trunk_at(p).x; }
    if (on(64u)) { d = melt(d, neck_at(p), 0.10); }
    d = melt(d, legs, 0.075);
    if (on(16u)) {
        // The root grows out of the rump; further out the tail only touches what it passes.
        let t = tail_at(p);
        d = melt(d, t.x, mix(0.05, 0.008, smoothstep(0.10, 0.25, t.y)));
    }
    if (on(128u)) { d = melt(d, head_at(p), 0.035); }
    if (has_collar()) { let c = collar_at(p); d = min(d, min(c.x, c.y)); }
    // The ledge carries it: soft parts press flat on it.
    if (ground.w > 0.5) {
        let out = max(max(ground.x - p.x, p.x - ground.y), 0.0);
        d = max(d, ground.z - 0.004 - p.y - out);
    }
    return d;
}

fn line_to(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let ba = b - a;
    return length(p - a - ba * sat(dot(p - a, ba) / max(dot(ba, ba), 1e-8)));
}

fn mouth_at(q: vec3f) -> f32 {
    return ball(q - vec3f(0.0, -0.105 - 0.045 * jaw, 0.165), vec3f(0.050 * sqrt(jaw), 0.066 * jaw + 0.001, 0.090));
}

// White fur on part `id`, above 0 where it is.
fn white_at(p: vec3f, id: i32) -> f32 {
    if (id == 6) {
        let chest = at(1, 28).xyz;
        let down = acos(clamp(trunk_at(p).z, -1.0, 1.0)) / PI;
        let front = dot(p - chest, 0.70 * normalize(chest - at(2, 28).xyz) - 0.75 * spine);
        return max((down - 0.80) * 3.0, (front - 0.135) * 4.0);
    }
    if (id == 7) {
        let a = at(0, 31).xyz;
        let w = normalize(at(1, 32).xyz - a);
        let out = p - a - w * dot(p - a, w);
        return (0.21 - abs(turn_of(out, -normalize(cross(beside, w)), beside))) * 3.0;
    }
    if (id == 8) {
        let q = in_head(p);
        let x = abs(q.x);
        let pads = length(vec2f(x * 0.85, q.y + 0.092)) - 0.070;
        return max(-pads, min(0.022 - x * 0.9 - 0.35 * (q.y + 0.03), 0.02 - q.y)) * 6.0 - step(q.z, 0.02);
    }
    return -1.0;
}

// The part nearest to p times 8, plus the place along it: legs 1..4 as in leg_at, 5 tail, 6 trunk, 7 neck,
// 8 head, 9 ears with how deep inside the ear it is, 10 collar, 11 bell.
fn part_at(p: vec3f) -> f32 {
    var id = 0.0;
    var d = 1e3;
    if (on(32u)) { let t = trunk_at(p); d = t.x; id = 48.0 + t.y; }
    if (on(64u)) { let t = neck_at(p); if (t < d) { d = t; id = 56.5; } }
    for (var i = 0; i < 4; i++) {
        if (!on(1u << u32(i))) { continue; }
        let t = leg_at(p, i);
        if (t.x < d) { d = t.x; id = f32(i + 1) * 8.0 + t.y; }
    }
    if (on(16u)) { let t = tail_at(p); if (t.x < d) { d = t.x; id = 40.0 + t.y; } }
    if (on(128u)) {
        let q = in_head(p);
        let e = ear_at(q);
        let ear = e.d * skull.w;
        var face = 0.0;
        if (params.style == style_flat_line) { face = dome_at(q) * skull.w; } else { face = face_at(q) * skull.w; }
        if (min(face, ear) < d + select(0.0, 0.012, params.style == style_flat_line)) {
            d = min(face, ear);
            id = 64.5;
            if (ear < face) {
                // The hollow ends above the brow of the cat's own head, which rises round the ear.
                let low = select(0.24, 0.10, params.style == style_flat_line);
                id = 72.0 + 0.999 * smoothstep(0.74, 0.66, abs(e.across)) * smoothstep(-0.004, 0.004, e.front) * smoothstep(0.86, 0.80, e.high) * smoothstep(low, low + 0.06, e.high);
            }
        }
    }
    if (has_collar()) {
        let c = collar_at(p);
        if (min(c.x, c.y) < d + 0.002) { id = select(80.5, 88.5, c.y < c.x); }
    }
    return id;
}

// What a pixel shows: x depth, y way to the outline, z the part, w light and white fur, 12 bits each.
fn seen_at(p: vec3f, way: f32, px: f32) -> vec4f {
    let part = part_at(p);
    var both = 0.0;
    if (params.style == style_poster) {
        let e = max(0.004, px);
        var n = vec3f(0.0);
        for (var i = 0; i < 4; i++) {
            let look_to = vec3f(vec3i(((i + 3) >> 1u) & 1, (i >> 1u) & 1, i & 1) * 2 - 1);
            n += look_to * cat(p + look_to * e);
        }
        let light = dot(normalize(n), normalize(vec3f(-0.35, 0.80, 0.50)));
        let white = clamp(white_at(p, i32(part / 8.0)), -1.0, 1.0);
        both = floor((light * 0.5 + 0.5) * 4095.0) * 4096.0 + floor((white * 0.5 + 0.5) * 4095.0);
    }
    return vec4f(p.z, way, part, both);
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let unit = 1.0 / params.size;
    let p = vec2f(v.uv.x * pn.resolution.x / pn.resolution.y, 1.0 - v.uv.y) * unit;
    let px = unit * pn.texel.y;
    let none = vec4f(-99.0, 1e3, 0.0, 0.0);
    let box = at(4, 0);
    // Room for the contour, and for a drawn head that is larger than the cat's own.
    let line_w = 0.08 + 1.6 * max(params.outline, 1.2 * px);
    let margin = 0.04 + line_w + 2.0 * px;
    if (at(4, 1).x < 0.5 || any(p < box.xy - margin) || any(p > box.zw + margin)) { return none; }
    // Shorter locks than in fur: a contour round long ones frays.
    coat_a = 0.45 * at(3, 5);
    coat_b = at(3, 6);
    skull = at(3, 0);
    f = at(3, 1).xyz;
    laid = at(3, 1).w;
    fold = at(3, 7).xy;
    u = at(3, 2).xyz;
    s = at(3, 3).xyz;
    jaw = at(3, 3).w;
    spine = at(3, 8).xyz;
    beside = at(3, 9).xyz;
    twist = at(3, 11).xyz;
    ahead = at(3, 10).xyz;
    ground = vec4f(at(4, 5).xy, at(4, 4).wz);
    if (params.style == style_flat_line) { turn_head(); }

    // ---- Which parts are near
    let reach = 0.13 + line_w + 2.0 * px;
    let fur = 0.09 * max(coat_a.x, max(coat_a.y, coat_a.w));
    parts = 0u;
    for (var i = 0; i < 4; i++) {
        let c = i * 4;
        let upper = min(flat_cone(p, c), flat_cone(p, c + 1));
        let lower = min(flat_cone(p, c + 2), flat_cone(p, c + 3));
        if (min(upper - fur, lower) < reach) { parts |= 1u << u32(i); }
    }
    for (var i = 16; i < 21; i++) {
        let a = at(0, i);
        let b = at(1, i);
        let m = at(2, i).xy;
        let d = min(line_to(p, a.xy, m), line_to(p, m, b.xy));
        if (d < max(a.w, b.w) + 0.06 * coat_a.z + reach + 0.05) { parts |= 16u; }
    }
    let t0 = at(0, 28).xy;
    let t1 = at(1, 28).xy;
    let tm = at(2, 28).xy;
    let along_back = min(line_to(p, t0, tm), line_to(p, tm, t1)) - 0.25 * coat_b.y;
    if (min(along_back, flat_cone(p, 33)) < fur + reach) { parts |= 32u; }
    if (min(flat_cone(p, 31), flat_cone(p, 32)) < fur + reach) { parts |= 64u; }
    if (distance(p, skull.xy) < (0.31 + 0.17 * max(coat_b.z - 0.5, 0.0) + 0.05 * coat_b.w) * skull.w + reach) { parts |= 128u; }
    if (parts == 0u) { return none; }

    // ---- Towards the surface
    let deep = at(4, 4);
    var z = deep.y + 0.06;
    var nearest = 1e3;
    var nearest_z = z;
    var pace = 0.85;
    if (max(fur, coat_a.z) > 0.02) { pace = 0.50; }
    for (var i = 0; i < 90; i++) {
        let d = cat(vec3f(p, z));
        if (d < nearest) { nearest = d; nearest_z = z; }
        if (d < 0.0006) { nearest = 0.0; break; }
        z -= max(d * pace, 0.0025);
        if (z < deep.x) { break; }
    }
    if (nearest > px) { return vec4f(-99.0, nearest, 0.0, 0.0); }
    return seen_at(vec3f(p, nearest_z), nearest, px);
}
