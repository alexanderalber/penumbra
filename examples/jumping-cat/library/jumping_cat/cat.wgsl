// Draws the cat of pose.wgsl. Its parts are soft solids that melt into each other; each pixel looks
// straight at the wall and walks towards the surface, so the edge is crisp at any size. Markings
// are fixed to the part they lie on and move with it. A pixel only looks at the parts near it, and
// the ones outside the box round the cat are left empty at once.
//
// solid.wgsl has a copy of the shape, everything down to `cat`, for the styles poster and flat_line.
// drawn.wgsl has copies of `ball`, `in_head`, `mouth_at` and `guides`. A change here belongs there too.
//
// in0: pose.wgsl's picture, in1: the timetable of plan.wgsl (for `guide`)
//
// @param style choice(coat|silhouette|line|silhouette_line|poster|flat_line) = coat -- coat: fur with markings, light and a face; silhouette: one flat colour with a crisp edge; line: the outline alone, clear inside; silhouette_line: both; poster and flat_line are drawn by drawn.wgsl
// @param size float = 0.13 0.02..0.6 -- height of the cat's shoulders as a share of the picture's height
// @param fill color = [0.85, 0.83, 0.78, 1] -- colour of the silhouette; black draws a dark cat before lit content, not used by poster and flat_line
// @param body color = [0.175, 0.112, 0.064, 1] -- ground colour of the coat
// @param stripe color = [0.014, 0.011, 0.009, 1] -- colour of stripes, back and tail tip, not used by poster and flat_line
// @param white color = [0.72, 0.695, 0.65, 1] -- colour of bib, belly, muzzle and paws
// @param stripes float = 1 0..1 -- strength of the stripes, not used by poster and flat_line
// @param saddle float = 0.95 0..1 -- how dark the back and the tail are, not used by poster and flat_line
// @param rings float = 0.5 0..1 -- strength of the rings on the tail, not used by poster and flat_line
// @param tail_tip float = 1 0..1 -- how dark the tip of the tail is
// @param bib float = 1 0..1 -- white on throat, chest and belly
// @param muzzle float = 1 0..1 -- white round nose and chin
// @param blaze float = 0 0..1 -- white line from the nose up between the eyes, not used by poster and flat_line
// @param socks_front float = 0.5 0..1 -- how far the white of the forepaws reaches up; 0: none
// @param socks_hind float = 0.6 0..1 -- how far the white of the hind paws reaches up; 0: none
// @param nose color = [0.62, 0.23, 0.21, 1] -- colour of the nose
// @param ear_inside color = [0.55, 0.36, 0.28, 1] -- colour inside the ears
// @param eyes color = [0.42, 0.50, 0.10, 1] -- colour of the eyes
// @param show_eyes bool = true -- eyes in the silhouette and the outline, not used by poster and flat_line
// @param glow float = 0 0..2 -- soft light round the eyes, not used by poster and flat_line
// @param shade float = 1 0..1 -- light and shadow on the coat; 0: flat colours
// @param far_side float = 0.5 0..1 -- how much darker the coat of the far legs is, not used by poster and flat_line
// @param far_legs float = 0 0..1 -- how much darker the far legs of a silhouette are; 0: they merge into it
// @param light float = 1 0.2..3 -- brightness of the coat, not used by poster and flat_line
// @param rim float = 0.6 0..3 -- light along the upper edge, which lifts a dark coat off a dark wall, not used by poster and flat_line
// @param rim_color color = [0.75, 0.85, 1.0, 1] -- colour of that light, not used by poster and flat_line
// @param outline float = 0.02 0.002..0.1 -- width of the outline as a share of the cat's shoulder height, for the styles with a line
// @param outline_color color = [0.35, 0.85, 1.0, 1] -- colour of the outline
// @param whiskers bool = true -- whiskers of the coat style
// @param guide bool = false -- shows every ledge with its number, red where the cat comes late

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

fn head_at(p: vec3f) -> f32 {
    let q = in_head(p);
    return melt(face_at(q), ear_at(q).d, 0.050) * skull.w;
}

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
    // The ledge carries it: soft parts press flat on it.
    if (ground.w > 0.5) {
        let out = max(max(ground.x - p.x, p.x - ground.y), 0.0);
        d = max(d, ground.z - 0.004 - p.y - out);
    }
    return d;
}

// ---- The coat

// Stripes across `v`, one per whole number, `share` of the way dark.
fn band(v: f32, share: f32, fine: f32) -> f32 {
    return smoothstep(1.0 - share - fine, 1.0 - share + fine, abs(fract(v) - 0.5) * 2.0);
}

// A stripe down the flank, or (`dash` 1) a short one low between two others. Each has a length, a
// width and a place of its own and tapers to its end.
fn stripe(v: f32, down: f32, dash: f32) -> f32 {
    let own = floor(v + 0.5);
    let h = fract(sin(own * 12.9898 + dash * 4.1 + 2.0) * 437.585);
    let g = fract(h * 17.31);
    let x = v - own + (h - 0.5) * 0.24 + 0.07 * sin(down * 9.0 + g * 6.3);
    var half = (0.23 + 0.07 * params.saddle) * (0.75 + 0.5 * g) * (1.0 - smoothstep(0.22, 0.56 + 0.26 * h, down));
    if (dash > 0.5) {
        let from_d = 0.44 + 0.16 * g;
        half = 0.13 * sin(PI * sat((down - from_d) / (0.16 + 0.16 * h)));
    }
    let fine = 0.06 + 0.05 * coat_a.x;
    return smoothstep(fine, -fine, abs(x) - half) * smoothstep(0.02, 0.06, half);
}

fn face_coat(q: vec3f) -> vec3f {
    let a = abs(q.x);
    let dark = params.stripe.rgb;
    let warm = params.body.rgb;
    let white = params.white.rgb;
    var c = warm;
    // The M on the forehead, and its lines that run on over the crown.
    let up = q.y - 0.5 * max(q.z - 0.08, 0.0);
    let m = band(a * 15.0 + 0.12 * sin(q.y * 34.0) + 0.5, 0.52, 0.18) * smoothstep(0.030, 0.050, up + 0.30 * a) * smoothstep(0.140, 0.115, a);
    // A line from the outer corner of the eye over the cheek, and one below it.
    let line1 = smoothstep(0.017, 0.008, abs(q.y - 0.004 + 0.28 * (q.z - 0.08))) * smoothstep(0.115, 0.085, q.z) * smoothstep(0.09, 0.12, a);
    let line2 = smoothstep(0.016, 0.007, abs(q.y + 0.050 - 0.30 * (q.z - 0.02))) * smoothstep(0.075, 0.05, q.z) * smoothstep(0.10, 0.13, a);
    c = mix(c, dark, 0.7 * params.saddle * smoothstep(0.07, 0.14, up));
    c = mix(c, dark, sat(max(m, max(line1, line2)) * params.stripes * 0.95));
    // Light round the eyes.
    let e = length((vec3f(a, q.yz) - vec3f(0.078, 0.012, 0.140)) * vec3f(0.8, 1.0, 0.7));
    c = mix(c, mix(warm, white, 0.45), 0.28 * smoothstep(0.066, 0.040, e));
    let pads = length((vec3f(a, q.yz) - vec3f(0.018, -0.082, 0.165)) * vec3f(0.95, 1.0, 0.8));
    let nose_side = smoothstep(0.030, 0.018, a) * smoothstep(-0.005, -0.02, q.y) * step(0.1, q.z);
    let chin = smoothstep(0.108, 0.098, length(vec2f(a, (q.y + 0.165) * 1.15))) * smoothstep(-0.04, 0.0, q.z);
    let w = max(max(smoothstep(0.066, 0.058, pads), nose_side), chin) * params.muzzle;
    let line = smoothstep(0.020 + 0.012 * smoothstep(0.05, -0.02, q.y), 0.012, a + 0.10 * max(q.y - 0.05, 0.0))
        * smoothstep(0.125, 0.09, q.y) * step(0.05, q.z) * params.blaze;
    return mix(c, white, sat(max(w, line)));
}

fn coat(p: vec3f) -> vec3f {
    let dark = params.stripe.rgb;
    let base = params.body.rgb;
    let white = params.white.rgb;
    var sum = vec3f(0.0);
    var all = 0.0;
    let soft = 0.024;
    let chest = at(1, 28).xyz;
    if (on(32u)) {
        let t = trunk_at(p);
        let w = exp(-max(t.x, 0.0) / soft);
        let fuzz = coat_a.x * (locks(-t.y * 0.8 + 0.25 * (1.0 - t.z), turn_of(p - chest, spine, beside), 9.0, 17.0) - 0.4);
        // Mackerel: narrow upright stripes from the line along the spine down the flanks, side by
        // side like the bones of a fish, with short dashes between their thin ends.
        let down = 0.5 - 0.5 * t.z;
        let hips = at(0, 28).xyz;
        let beyond = max(dot(hips - p, normalize(at(2, 28).xyz - hips)), 0.0) * 1.2;
        let v = (t.y - beyond) * 10.0 + 0.9 * (down - 0.3) * (0.5 - t.y) + 0.10 * fuzz;
        var m = max(stripe(v, down, 0.0), stripe(v + 0.5, down, 1.0));
        let line = down + 0.10 * fuzz + 0.05 * sin(v * 2.0 * PI);
        m = max(m * params.stripes, params.saddle * smoothstep(0.16 + 0.20 * params.saddle, 0.10, line));
        var c = mix(base, dark, sat(m));
        c = mix(c, white, params.bib * 0.9 * smoothstep(0.86, 0.92, down + 0.05 * fuzz));
        let front = dot(p - chest, 0.70 * normalize(chest - at(2, 28).xyz) - 0.75 * spine);
        c = mix(c, white, params.bib * smoothstep(0.140, 0.160, front + 0.05 * fuzz));
        sum += c * w;
        all += w;
    }
    if (on(64u)) {
        let d = neck_at(p);
        let w = exp(-max(d, 0.0) / soft);
        let from_p = at(1, 32).xyz;
        let way = normalize(at(0, 31).xyz - from_p);
        let l = dot(p - from_p, way);
        let out = normalize(p - from_p - way * l);
        let fore = normalize(cross(beside, way));
        let fuzz = coat_a.y * (locks(l + 0.02, turn_of(out, fore, beside), 6.0, 12.0) - 0.4);
        let to_front = dot(out, fore);
        var c = mix(base, dark, params.stripes * 0.75 * band(l * 6.5 + 0.2 * to_front, 0.38, 0.2) * smoothstep(0.35, -0.1, to_front));
        c = mix(c, dark, params.saddle * 0.8 * smoothstep(-0.65, -0.88, to_front));
        c = mix(c, white, params.bib * smoothstep(0.46, 0.54, to_front + 0.25 * fuzz));
        sum += c * w;
        all += w;
    }
    for (var i = 0; i < 4; i++) {
        if (!on(1u << u32(i))) { continue; }
        let d = leg_at(p, i);
        let fore = i > 1;
        let w = exp(-max(d.x, 0.0) / mix(soft, 0.005, smoothstep(1.2, 1.8, d.y))) * smoothstep(0.1, 0.9, d.y);
        var c = mix(base, dark, params.stripes * 0.95 * band(d.y * select(3.0, 3.8, fore) + 0.10 * sin(p.x * 30.0), 0.42, 0.18) * smoothstep(-0.1, 0.4, d.y) * smoothstep(0.0, 0.03, seam));
        // The dark of the back runs down over shoulder and thigh.
        c = mix(c, dark, params.saddle * 0.85 * smoothstep(0.02, 0.12, dot(p - at(0, i * 4).xyz, spine + twist * select(-1.0, 1.0, fore))));
        let high = select(params.socks_hind, params.socks_front, fore);
        let sock = select(2.6 - 1.3 * high, 2.75 - 1.4 * high, fore);
        // The toes, hinted by two short lines.
        let tip = p - at(1, i * 4 + 3).xyz;
        let r = length(tip) / at(1, i * 4 + 3).w;
        let lean = atan2(tip.y, dot(tip, ahead));
        let crease = smoothstep(0.11, 0.03, min(abs(lean + 0.15), abs(lean - 0.50)) * r) * smoothstep(0.35, 0.6, length(vec2f(tip.y, dot(tip, ahead))) / at(1, i * 4 + 3).w) * smoothstep(1.35, 1.1, r);
        c = mix(c, white, smoothstep(sock - 0.05, sock + 0.05, d.y) * step(0.01, high));
        c *= (1.0 - 0.45 * crease) * (1.0 - 0.6 * params.far_side * (1.0 - at(2, i * 4).w));
        sum += c * w;
        all += w;
    }
    if (on(16u)) {
        let d = tail_at(p);
        let w = exp(-max(d.x, 0.0) / mix(soft, 0.005, smoothstep(0.10, 0.25, d.y)));
        let wisp = 0.05 * coat_a.z * sin(d.y * 40.0 + p.x * 70.0 + p.y * 50.0);
        var c = mix(base, dark, params.rings * band(d.y * 8.5, 0.5, 0.2));
        c = mix(c, dark, max(params.saddle * 0.92, params.tail_tip * smoothstep(0.62, 0.86, d.y + wisp)));
        sum += c * w;
        all += w;
    }
    if (on(128u)) {
        let q = in_head(p);
        let e = ear_at(q);
        let face = face_at(q);
        let w = 3.0 * exp(-max(min(face, e.d), 0.0) / (0.5 * soft));
        var c = face_coat(q);
        var ear = mix(base, dark, max(params.saddle * 0.7, 0.25 * params.stripes));
        let inner = smoothstep(0.90, 0.72, abs(e.across)) * smoothstep(-0.004, 0.004, e.front) * smoothstep(0.94, 0.80, e.high);
        ear = mix(ear, params.ear_inside.rgb * mix(0.65, 1.0, abs(e.across)), inner);
        // Pale hair grows out of the ear.
        let hair = smoothstep(0.62, 0.25, e.high + 0.35 * abs(fract(e.across * 3.0) - 0.5)) * coat_b.w;
        ear = mix(ear, mix(white, base, 0.35), sat(hair) * inner * 0.8);
        ear = mix(ear, dark, smoothstep(0.90, 1.0, e.high) * sat(coat_b.w * 2.0));
        c = mix(c, ear, smoothstep(0.012, 0.0, e.d - face));
        sum += c * w;
        all += w;
    }
    return sum / max(all, 1e-5);
}

fn over(low: vec4f, c: vec3f, a: f32) -> vec4f {
    return vec4f(c * a, a) + low * (1.0 - a);
}

fn line_to(p: vec2f, a: vec2f, b: vec2f) -> f32 {
    let ba = b - a;
    return length(p - a - ba * sat(dot(p - a, ba) / max(dot(ba, ba), 1e-8)));
}

fn digit(p: vec2f, n: i32) -> f32 {
    // Seven segments in a box 0.6 wide and 1 high round 0.
    let on = array<i32, 10>(0x77, 0x24, 0x5d, 0x6d, 0x2e, 0x6b, 0x7b, 0x25, 0x7f, 0x6f);
    let bits = on[clamp(n, 0, 9)];
    let x = 0.26;
    let y = 0.42;
    var d = 1e3;
    if ((bits & 1) != 0) { d = min(d, line_to(p, vec2f(-x, y), vec2f(x, y))); }
    if ((bits & 2) != 0) { d = min(d, line_to(p, vec2f(-x, y), vec2f(-x, 0.0))); }
    if ((bits & 4) != 0) { d = min(d, line_to(p, vec2f(x, y), vec2f(x, 0.0))); }
    if ((bits & 8) != 0) { d = min(d, line_to(p, vec2f(-x, 0.0), vec2f(x, 0.0))); }
    if ((bits & 16) != 0) { d = min(d, line_to(p, vec2f(-x, 0.0), vec2f(-x, -y))); }
    if ((bits & 32) != 0) { d = min(d, line_to(p, vec2f(x, 0.0), vec2f(x, -y))); }
    if ((bits & 64) != 0) { d = min(d, line_to(p, vec2f(-x, -y), vec2f(x, -y))); }
    return d;
}

// The ledges with their numbers: green, red where the cat comes late.
fn guides(p: vec2f, px: f32) -> vec4f {
    var c = vec4f(0.0);
    let n = i32(textureLoad(in1, vec2i(0, 0), 0).z);
    for (var i = 1; i <= min(n, 64); i++) {
        let e = textureLoad(in1, vec2i(4, i), 0);
        let t = textureLoad(in1, vec2i(5, i), 0);
        let col = select(vec3f(0.1, 0.9, 0.35), vec3f(1.0, 0.12, 0.05), t.z > 0.02);
        let d = line_to(p, vec2f(e.x, e.z), vec2f(e.y, e.z)) - 1.5 * px;
        let at = (p - vec2f((e.x + e.y) * 0.5, e.z - 0.28)) / 0.3;
        var w = digit(at - vec2f(select(0.0, 0.42, i > 9), 0.0), i % 10);
        if (i > 9) { w = min(w, digit(at + vec2f(0.42, 0.0), i / 10)); }
        let a = max(sat(0.5 - d / px), sat(0.5 - (w * 0.3 - 0.02) / px));
        c = over(c, col, a);
    }
    return c;
}

// An eye: distance to its edge, the place in it, the height of the upper lid there, 1 near it.
struct Eye { d: f32, x: f32, y: f32, top: f32, w: f32 }

const EYE: vec3f = vec3f(0.076, 0.012, 0.142);

fn eye(q: vec3f) -> Eye {
    let r = vec3f(abs(q.x), q.yz) - EYE;
    let lids = at(3, 2).w;
    let calm = at(3, 4).y;
    let x = dot(r, vec3f(0.80, 0.0, -0.60));
    let y = r.y - 0.20 * (1.0 - 0.45 * calm) * x;
    let arc = max(1.0 - x * x / (0.037 * 0.037), 0.0);
    // The upper lid comes down as it closes; the lower one hardly moves.
    let top = mix(-0.014, mix(0.031, 0.017, calm), lids) * pow(arc, 0.7);
    let bottom = -mix(0.018, 0.020 - 0.007 * calm, lids) * pow(arc, 0.8);
    return Eye(max(max(y - top, bottom - y), abs(x) - 0.037), x, y, top, step(-0.06, r.z));
}

// A soft glow round the eyes that face the audience.
fn halo(p: vec2f) -> vec3f {
    var sum = 0.0;
    for (var i = 0; i < 2; i++) {
        let k = f32(i * 2 - 1);
        let e = skull.xyz + (s * EYE.x * k + u * EYE.y + f * EYE.z) * skull.w;
        let faces = smoothstep(0.1, 0.4, dot(f * 0.86 + s * 0.50 * k, vec3f(0.0, 0.0, 1.0)));
        let r = distance(p, e.xy);
        sum += faces * exp(-r * r / 0.006);
    }
    return params.eyes.rgb * params.glow * 0.6 * sum * at(3, 2).w;
}

// 1 on a leg of the far side, 0 on everything else.
fn far_leg(p: vec3f) -> f32 {
    var d = 1e3;
    var far = 0.0;
    if (on(32u)) { d = trunk_at(p).x; }
    if (on(64u)) { d = min(d, neck_at(p)); }
    if (on(16u)) { d = min(d, tail_at(p).x); }
    if (on(128u)) { d = min(d, head_at(p)); }
    for (var i = 0; i < 4; i++) {
        if (!on(1u << u32(i))) { continue; }
        let l = leg_at(p, i).x;
        far = mix(far, 1.0 - at(2, i * 4).w, smoothstep(0.012, -0.004, l - d));
        d = min(d, l);
    }
    return far;
}

fn mouth_at(q: vec3f) -> f32 {
    return ball(q - vec3f(0.0, -0.105 - 0.045 * jaw, 0.165), vec3f(0.050 * sqrt(jaw), 0.066 * jaw + 0.001, 0.090));
}

// The colour of the surface at p, lit from above and in front.
fn look(p: vec3f, px: f32) -> vec3f {
    let e = max(0.0035, px);
    // Four looks give the normal, two more along it how open the place is: dark between the legs,
    // under the chin and at the roots of the fur. One loop, so the shader compiles quickly.
    var n = vec3f(0.0);
    var open = 1.0;
    for (var i = 0; i < 6; i++) {
        var way = vec3f(vec3i(((i + 3) >> 1u) & 1, (i >> 1u) & 1, i & 1) * 2 - 1);
        var far = e;
        if (i > 3) { way = n; far = select(0.05, 0.13, i == 5); }
        let d = cat(p + way * far);
        if (i < 4) { n += way * d; } else { open *= sat(select(0.35 + 0.65 * d / far, 0.5 + 0.5 * d / far, i == 5)); }
        if (i == 3) { n = normalize(n); }
    }
    var c = coat(p);
    var wet = 0.0;
    var in_eye = vec4f(0.0);

    if (on(128u)) {
        let q = in_head(p);
        let face = face_at(q);
        if (jaw > 0.02) {
            let a = vec3f(abs(q.x), q.yz);
            let inside = mouth_at(q);
            let tongue = smoothstep(0.030, 0.026, a.x) * step(q.y, -0.095 - 0.060 * jaw);
            var flesh = mix(vec3f(0.16, 0.025, 0.030), vec3f(0.62, 0.22, 0.22), tongue);
            flesh = mix(flesh, vec3f(0.85, 0.82, 0.74), smoothstep(0.003, 0.0, fangs(a)));
            c = mix(c, flesh, smoothstep(0.004, 0.001, inside) * smoothstep(0.02, 0.1, jaw));
        }
        if (face < 0.012 && q.z > 0.03) {
            let a = vec3f(abs(q.x), q.yz);
            let dark = params.stripe.rgb * 0.3 + 0.002;
            let fine = px / skull.w;
            // Mouth: two arcs under the nose.
            let line = abs(q.y + 0.090 - 14.0 * (a.x - 0.022) * (a.x - 0.022)) + 0.6 * max(a.x - 0.040, 0.0);
            c = mix(c, c * 0.25, smoothstep(0.004 + fine, 0.001, line) * step(0.13, q.z) * (1.0 - sat(jaw * 3.0)));
            c = mix(c, c * 0.35, smoothstep(0.003 + fine, 0.001, a.x) * step(q.y, -0.05) * step(-0.088, q.y) * step(0.15, q.z));
            // Nose
            let t = max(a.x * 0.85 - (q.y + 0.062) * 0.72, q.y + 0.030 - 0.10 * a.x);
            c = mix(c, params.nose.rgb, smoothstep(fine, -fine, t) * step(0.15, q.z));
            if (t < 0.0 && q.z > 0.15) { wet = 0.35; }
            let hole = length((a.xy - vec2f(0.013, -0.045)) * vec2f(1.0, 1.4)) - 0.004;
            c = mix(c, params.nose.rgb * 0.12, smoothstep(fine, -fine, hole) * step(0.15, q.z));
            // Eyes
            let e = eye(q);
            let d = e.d;
            let y = e.y;
            let lids = at(3, 2).w;
            if (d < 0.02 && e.w > 0.0) {
                c = mix(c, dark, smoothstep(0.0060 + fine, 0.0035, d));
                let inside = smoothstep(fine, -fine, d) * smoothstep(0.02, 0.15, lids);
                let g = vec2f(e.x + 0.002, y - 0.003);
                let away = length(g);
                var iris = params.eyes.rgb * mix(1.25, 0.55, smoothstep(0.010, 0.034, away));
                iris *= 0.75 + 0.5 * smoothstep(0.02, -0.02, y);
                let wide = mix(0.0055, 0.021, at(3, 4).x);
                let pupil = length(vec2f(g.x * 0.023 / wide, g.y)) - 0.023;
                iris = mix(iris, vec3f(0.002), smoothstep(fine, -fine, pupil * wide / 0.023));
                // Shadow of the lid, and a light in the eye.
                iris *= mix(0.45, 1.0, smoothstep(0.0, 0.012, e.top - y));
                let spark = length(vec2f(e.x * sign(q.x) * sign(s.z + 1e-4) + 0.008, y - 0.010)) - 0.0058;
                let shine = smoothstep(fine, -fine, spark) * inside * smoothstep(0.3, 0.6, lids);
                in_eye = vec4f(mix(iris * 0.8, vec3f(0.95), shine), inside);
            }
        }
    }
    // Soft light from above, a little of it round the edges, and the sky's from everywhere.
    let lamp = normalize(vec3f(-0.30, 0.85, 0.55));
    let wrap = sat((dot(n, lamp) + 0.45) / 1.45);
    let sky = 0.5 + 0.5 * n.y;
    let lit = (0.22 + 0.30 * sky + 0.95 * wrap * wrap) * mix(0.30, 1.0, open);
    var col = c * mix(1.0, lit * 1.15, params.shade);
    let edge = pow(1.0 - sat(n.z), 3.0);
    col += params.rim * params.rim_color.rgb * edge * sat(0.35 + 0.75 * n.y) * open * (0.05 + 0.35 * c);
    col += wet * pow(sat(dot(n, normalize(lamp + vec3f(0.0, 0.0, 1.0)))), 30.0);
    return mix(col, in_eye.rgb, in_eye.w) * params.light;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let unit = 1.0 / params.size;
    let p = vec2f(v.uv.x * pn.resolution.x / pn.resolution.y, 1.0 - v.uv.y) * unit;
    let px = unit * pn.texel.y;
    var out = vec4f(0.0);
    if (params.guide != 0u) { out = guides(p, px); }
    let box = at(4, 0);
    let facts = at(4, 1);
    let lined = params.style >= style_line;
    let flat_look = params.style != style_coat;
    var line_w = 0.0;
    if (lined) { line_w = max(params.outline, 1.2 * px); }
    let margin = 0.04 + 0.2 * step(0.001, params.glow) + line_w + 2.0 * px;
    if (facts.x < 0.5 || any(p < box.xy - margin) || any(p > box.zw + margin)) {
        return out;
    }
    coat_a = at(3, 5);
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
    if (parts == 0u) {
        if (params.glow > 0.0 && params.show_eyes != 0u) { out = vec4f(out.rgb + halo(p), out.a); }
        return out;
    }

    // ---- Towards the surface
    let deep = at(4, 4);
    var z = deep.y;
    var nearest = 1e3;
    var nearest_z = z;
    var hit = false;
    // An edge before what lies further back: it covers part of the pixel.
    var edge = 1e3;
    var edge_z = z;
    var last = 1e3;
    var pace = 0.85;
    if (max(fur, coat_a.z) > 0.02) { pace = 0.50; }
    for (var i = 0; i < 90; i++) {
        let d = cat(vec3f(p, z));
        if (d < nearest) { nearest = d; nearest_z = z; }
        if (last < px && d > last && edge > px) { edge = last; edge_z = z + max(last * 0.8, 0.002); }
        if (d < 0.0006) { hit = true; break; }
        last = d;
        z -= max(d * pace, 0.0025);
        if (z < deep.x) { break; }
    }
    var cover = sat(1.0 - nearest / px);
    if (hit) { cover = 1.0; }
    if (lined) {
        out = over(out, params.outline_color.rgb, sat(0.5 - (nearest - line_w) / px) * (1.0 - cover) * params.outline_color.a);
    }
    if (flat_look) {
        // One flat colour. The far legs merge into it, or are a little darker.
        if (params.style != style_line) {
            var c = params.fill.rgb;
            if (params.far_legs > 0.0 && (parts & 15u) != 0u) { c *= 1.0 - params.far_legs * far_leg(vec3f(p, nearest_z)); }
            out = over(out, c, cover * params.fill.a);
        }
        if (params.show_eyes != 0u && on(128u) && cover > 0.0) {
            let e = eye(in_head(vec3f(p, nearest_z)));
            out = over(out, params.eyes.rgb, e.w * smoothstep(px, -px, e.d * skull.w) * smoothstep(0.03, 0.2, at(3, 2).w) * cover);
        }
    } else {
        for (var i = 0; i < 2; i++) {
            let part = select(cover, select(0.0, sat(1.0 - edge / px), hit && edge < px), i == 1);
            if (part > 0.0) { out = over(out, look(vec3f(p, select(nearest_z, edge_z, i == 1)), px), part); }
        }
    }
    if (params.glow > 0.0 && params.show_eyes != 0u) { out = vec4f(out.rgb + halo(p), out.a); }
    // Too fine for a small picture: they fade before they run together.
    let seen = smoothstep(0.030, 0.012, px);
    if (params.whiskers != 0u && !flat_look && seen > 0.0) {
        for (var i = 0; i < 2; i++) {
            let k = f32(i * 2 - 1);
            // Reveal the far cheek over the turn, before the head faces us.
            let shown = smoothstep(-0.88, 0.28, s.z * k + 0.32 * f.z);
            if (shown <= 0.0) { continue; }
            let root = skull.xyz + (f * 0.175 - u * 0.066 + s * 0.050 * k) * skull.w;
            for (var j = -1; j < 3; j++) {
                let g = f32(j);
                let way = s * k * 0.27 + f * (0.05 - 0.03 * g) + u * (0.05 - 0.045 * g);
                let a = root + u * (-0.010 * g) * skull.w + f * (-0.012 * abs(g)) * skull.w;
                let b = a + way * skull.w;
                let m = (a + b) * 0.5 + u * 0.040 * skull.w;
                let hair = curve(vec3f(p, 0.0), vec3f(a.xy, 0.0), vec3f(m.xy, 0.0), vec3f(b.xy, 0.0));
                // Taper along the curve even when it points towards us. Keep a
                // pixel of coverage and fade the tips as they cross the silhouette.
                let fine = max(0.0028 * (1.0 - 0.7 * hair.y), 0.5 * px);
                let ink = sat(0.5 - (hair.x - fine) / px) * 0.60 * (1.0 - 0.80 * hair.y);
                out = over(out, params.white.rgb * params.light, ink * shown * seen);
            }
        }
    }
    return out;
}
