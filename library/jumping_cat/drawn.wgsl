// Draws the cat in flat shapes and lines: the styles poster and flat_line. The solid cat is worked
// out by solid.wgsl, which leaves for each pixel the part it shows and the way to the outline.
//
// The functions down to `guides` are copies from cat.wgsl and solid.wgsl. A shader cannot take
// functions from another file, so a change there belongs here too.
//
// in0: pose.wgsl's picture, in1: the timetable of plan.wgsl (for `guide`)
// in2: solid.wgsl's picture: x depth; y way to the outline, 0 on the
// cat; z part * 8 + place along it; w for poster, light and white fur in 12 bits each. Parts: 1..4 legs
// (left hind, right hind, left fore, right fore), 5 tail, 6 trunk, 7 neck, 8 head, 9 ears, 10 collar, 11 bell.
//
// @param style choice(coat|silhouette|line|silhouette_line|poster|flat_line) = poster -- poster: two tones, inked edges and a light contour; flat_line: one flat colour, lines of one width and large round eyes; the others are drawn by cat.wgsl
// @param size float = 0.13 0.02..0.6 -- height of the cat's shoulders as a share of the picture's height
// @param body color = [0.90, 0.27, 0.03, 1] -- colour of the cat
// @param shadow color = [0.42, 0.045, 0.02, 1] -- colour of its shadow side in poster
// @param white color = [1.0, 0.80, 0.45, 1] -- colour of chest, muzzle, paws and tail tip in poster
// @param ink color = [0.0, 0.0, 0.0, 1] -- colour of the lines inside and the pupils
// @param nose color = [0.0, 0.0, 0.0, 1] -- colour of the nose
// @param ear_inside color = [0.42, 0.045, 0.02, 1] -- colour inside the ears
// @param eyes color = [0.80, 0.95, 0.20, 1] -- colour of the eyes, in flat_line also of the bell
// @param outline float = 0.03 0.002..0.1 -- width of the contour as a share of the cat's shoulder height
// @param outline_color color = [1.0, 0.80, 0.45, 1] -- colour of the contour, in flat_line also of collar, whiskers and tail tip
// @param shade float = 1 0..1 -- strength of the shadow side
// @param far_legs float = 0 0..1 -- how much darker the far legs are
// @param bib float = 1 0..1 -- white on throat, chest and belly
// @param muzzle float = 1 0..1 -- white round nose and chin
// @param socks_front float = 0.5 0..1 -- how far the white of the forepaws reaches up; 0: none
// @param socks_hind float = 0.6 0..1 -- how far the white of the hind paws reaches up; 0: none
// @param tail_tip float = 1 0..1 -- strength of the other colour at the tip of the tail
// @param whiskers bool = true -- two straight whiskers on each cheek in flat_line
// @param guide bool = false -- shows every ledge with its number, red where the cat comes late

const PI: f32 = 3.14159265;

fn sat(v: f32) -> f32 { return clamp(v, 0.0, 1.0); }

fn at(row: i32, i: i32) -> vec4f { return textureLoad(in0, vec2i(i, row), 0); }

fn ball(p: vec3f, r: vec3f) -> f32 {
    let a = length(p / r);
    let d = a * (a - 1.0) / max(length(p / (r * r)), 1e-4);
    // Beside a very flat one that is far too short: at least the way to its box.
    return select(d, max(d, length(max(abs(p) - r, vec3f(0.0)))), a > 1.0);
}

// ---- The head, in its own space: x to its left, y to the crown, z to the nose.
fn in_head(p: vec3f) -> vec3f {
    let q = p - skull.xyz;
    return vec3f(dot(q, s), dot(q, u), dot(q, f)) / skull.w;
}

fn mouth_at(q: vec3f) -> f32 {
    return ball(q - vec3f(0.0, -0.105 - 0.045 * jaw, 0.165), vec3f(0.050 * sqrt(jaw), 0.066 * jaw + 0.001, 0.090));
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

var<private> f: vec3f;
var<private> u: vec3f;
var<private> s: vec3f;
var<private> skull: vec4f;
var<private> ahead: vec3f;
var<private> jaw: f32;
var<private> here: vec2f; // the place on the wall
var<private> px: f32;     // a pixel, in cat heights
var<private> pix: vec2i;

// What solid.wgsl found at a place beside this pixel, in pixels.
fn seen(o: vec2f) -> vec4f {
    let c = pix + vec2i(o);
    if (any(c < vec2i(0)) || any(c >= vec2i(pn.resolution))) { return vec4f(-99.0, 1e3, 0.0, 0.0); }
    return textureLoad(in2, c, 0);
}

fn id_of(g: vec4f) -> i32 { return i32(floor(g.z / 8.0)); }
fn along_of(g: vec4f) -> f32 { return g.z - 8.0 * floor(g.z / 8.0); }
fn cut(v: f32, soft: f32) -> f32 { return smoothstep(-soft, soft, v); }
fn paint(low: vec4f, c: vec3f, a: f32) -> vec4f { return over(low, c, sat(a)); }

// From where on a leg its edge is drawn on the trunk: from mid thigh where it is folded; not at all
// where the cat stands, so that no stray stroke is left on the flank.
fn hem(jd: i32) -> f32 {
    let c = (jd - 1) * 4;
    return mix(select(0.45, 0.15, jd > 2), 1.8, smoothstep(0.34, 0.46, distance(at(0, c).xyz, at(1, c + 1).xyz)));
}

// How far the head has to lie before or behind part g for an edge between them. Where the cheek
// only touches the forearm there is none.
fn touch(g: vec4f) -> f32 {
    return select(0.0, 0.06, id_of(g) <= 2 && along_of(g) > 1.2 && along_of(g) < 2.3);
}

// Whether a line belongs on part g, whose neighbour is h.
fn parted(g: vec4f, h: vec4f) -> bool {
    let id = id_of(g);
    let jd = id_of(h);
    let front = h.x - g.x;
    // Only the tail lies over itself.
    if (jd == id) { return id == 5 && front > 0.10; }
    // The collar is a line itself; the ears grow out of the head.
    if (max(id, jd) >= 10) { return false; }
    if (id >= 8 && jd >= 8) { return false; }
    // The head before the body, a paw before the head.
    if (jd >= 8) { return id >= 5 || front > touch(g); }
    if (id >= 8) { return jd <= 5 && front > touch(h); }
    if (jd == 5) { return front > 0.0 && along_of(h) > 0.17; }
    if (id == 5) { return along_of(g) > 0.17 && front > 0.05; }
    if (jd <= 4 && id <= 4) {
        // A folded thigh is drawn before the foreleg, which it almost touches.
        if (jd <= 2 && id > 2 && along_of(g) < 2.2 && along_of(h) > hem(jd)) { return front > -0.10; }
        if (id <= 2 && jd > 2 && along_of(h) < 2.2 && along_of(g) > hem(id)) { return front > 0.10; }
        return front > 0.02 && max(along_of(h), along_of(g)) > 0.6;
    }
    if (jd <= 4) { 
        // A folded thigh sinks into the belly and still has its edge.
        let from_l = hem(jd);
        return id != 7 && front > select(-0.01, -0.12, from_l < 0.6) && along_of(h) > from_l;
    }
    return false;
}

// Share of the pixels of the cat round this one that lie beyond an edge from here (x), or from which
// this one lies beyond an edge (y), within `wide` pixels.
fn beyond(g: vec4f, wide: f32) -> vec2f {
    let stride = max(1.0, wide / 6.0);
    let n = i32(floor(wide / stride));
    var sum = vec2f(0.0);
    var all = 0.0;
    for (var j = -n; j <= n; j++) {
        for (var i = -n; i <= n; i++) {
            let o = vec2f(f32(i), f32(j)) * stride;
            if (dot(o, o) > wide * wide) { continue; }
            let h = seen(round(o));
            all += 1.0;
            if (h.y > px) { continue; }
            if (parted(g, h)) { sum.x += 1.0; }
            if (parted(h, g)) { sum.y += 1.0; }
        }
    }
    return sum / all;
}

// 1 where the edge of a part before this one is nearer than `wide`: lines of even width.
fn lines(g: vec4f, wide: f32) -> f32 {
    let r = wide / px;
    // The way to the nearest pixel beyond an edge, as far as it matters.
    var way = r + 2.0;
    for (var k = 0; k < 4; k++) {
        let ring = max(r + 1.0 - f32(k), 0.0);
        let n = i32(clamp(ceil(ring * 2.0 * PI), 8.0, 128.0));
        for (var i = 0; i < n; i++) {
            let a = f32(i) * 2.0 * PI / f32(n);
            let ray = vec2f(cos(a), sin(a));
            let o = round(ring * ray);
            if (length(o) >= way) { continue; }
            let h = seen(o);
            if (h.y <= px && parted(g, h)) {
                // A single stray pixel makes no line.
                let next = seen(round((ring + 1.0) * ray));
                if (next.y > px || parted(g, next)) { way = length(o); }
            }
        }
    }
    // Whole pixels give the border of a line steps. The share of a disc that lies beyond the edge
    // tells the way more finely.
    if (way < r + 1.5 && way > r - 1.5) {
        let disc = 2.0 * r + 1.0;
        let x = way / disc;
        // The share beyond a straight edge at that way, and how fast it falls.
        let share = (acos(min(x, 1.0)) - x * sqrt(max(1.0 - x * x, 0.0))) / PI;
        let fall = 2.0 * sqrt(max(1.0 - x * x, 0.01)) / (PI * disc);
        way += clamp((share - beyond(g, disc).x) / fall, -0.7, 0.7);
    }
    var hit = sat(r + 0.5 - way);
    // The other border, along the edge itself.
    let near = beyond(g, 1.5);
    if (near.x + near.y > 0.0) {
        let both = beyond(g, 3.5);
        if (both.y > both.x) { hit = max(hit, sat(0.5 - (0.5 - both.y) * PI * 0.5 * 3.5)); }
    }
    // Where the cat lies flat on its ledge its parts end in one plane, and an edge there is none.
    let under = at(4, 4);
    if (under.z > 0.5) { hit *= smoothstep(0.006, 0.026, abs(here.y - under.w)); }
    return hit;
}

// How much of the pixel the collar covers, smooth over its neighbours.
fn collar_share() -> f32 {
    var sum = vec2f(0.0);
    for (var i = 0; i < 9; i++) {
        let o = vec2f(f32(i % 3), f32(i / 3)) - 1.0;
        let h = seen(o);
        let part = (2.0 - abs(o.x)) * (2.0 - abs(o.y));
        if (h.y <= px) { sum += part * vec2f(select(0.0, 1.0, id_of(h) == 10), 1.0); }
    }
    return sum.x / max(sum.y, 1e-3);
}

// Two straight bars on each cheek. They grow as the head turns to us: from the side they would lie
// across the cheek and the neck, and so they would on a head laid on its side.
fn bars(wide: f32) -> f32 {
    let grown = smoothstep(0.86, 0.99, f.z / max(length(f.xz), 1e-3)) * smoothstep(0.90, 0.97, u.y);
    if (grown <= 0.0) { return 0.0; }
    var sum = 0.0;
    for (var i = 0; i < 4; i++) {
        let k = f32((i & 1) * 2 - 1);
        let high = f32(i >> 1);
        let shown = smoothstep(-0.30, 0.20, s.z * k + 0.25 * f.z);
        let a = skull.xyz + (s * k * 0.180 + f * 0.050 + u * mix(-0.035, 0.030, high)) * skull.w;
        let b = a + (s * k * 0.140 + u * mix(0.0, 0.072, high)) * skull.w * grown;
        let ba = b.xy - a.xy;
        let l = max(length(ba), 1e-4);
        let q = here - a.xy;
        let x = dot(q, ba) / l;
        let y = (q.x * ba.y - q.y * ba.x) / l;
        sum = max(sum, sat(0.5 - max(abs(y) - wide, max(-x, x - l)) / px) * shown);
    }
    return sum * grown;
}

// The face of flat_line: round eyes, a small nose and a mouth of straight lines.
fn plain_face(low: vec4f, q: vec3f) -> vec4f {
    var out = low;
    let ink = params.ink.rgb;
    let fine = px / skull.w;
    let x = abs(q.x);
    let lids = pow(at(3, 2).w, 0.6);
    let calm = at(3, 4).y;
    // Laid on from straight ahead, so that they are circles when the cat looks at the audience.
    let r = vec2f(x - 0.088, q.y - 0.018);
    let on_face = step(0.0, q.z);
    let ring = length(r);
    let top = mix(-0.030, 0.062, lids * (1.0 - 0.12 * calm));
    // A lid that comes down stays round: a straight one looks cross.
    let edge = top - 9.0 * r.x * r.x * smoothstep(0.062, 0.030, top);
    let lid = cut(edge - r.y, fine) * on_face * step(0.12, lids);
    out = paint(out, ink, cut(0.066 - ring, fine) * lid);
    out = paint(out, params.eyes.rgb, cut(0.054 - ring, fine) * lid * cut(edge - 0.010 - r.y, fine));
    out = paint(out, ink, cut(mix(0.029, 0.041, at(3, 4).x) - ring, fine) * lid);
    if (lids < 0.12) {
        out = paint(out, ink, cut(-max(abs(r.y + 0.024) - 0.008, abs(r.x) - 0.052), fine) * on_face);
    } else {
        out = paint(out, ink, cut(0.0065 - abs(r.y - edge), fine) * cut(0.060 - ring, fine) * on_face * step(top, 0.022));
    }
    let front = step(0.08, q.z);
    out = paint(out, params.nose.rgb, cut(0.026 - length(vec2f(x, (q.y + 0.045) * 1.6)), fine) * front);
    // The mouth: a flat tray with a middle post; open, a round hole.
    let thick = 0.0075;
    let base = max(abs(q.y + 0.100) - thick, x - 0.050);
    let ends = max(abs(x - 0.050 + thick) - thick, max(q.y + 0.078, -0.1075 - q.y));
    let post = max(x - thick, max(q.y + 0.060, -0.1075 - q.y));
    var mouth = min(min(base, ends), post);
    if (jaw > 0.05) { mouth = min(post, length(vec2f(x, (q.y + 0.105) * mix(2.2, 0.9, jaw))) - 0.040); }
    return paint(out, ink, cut(-mouth, fine) * front);
}

// The face of poster: a cat's own, larger and plainer.
fn poster_face(low: vec4f, q: vec3f) -> vec4f {
    if (q.z < 0.02) { return low; }
    var out = low;
    let ink = params.ink.rgb;
    let fine = px / skull.w;
    let x = abs(q.x);
    let open = at(3, 2).w * (1.0 - 0.45 * at(3, 4).y);
    // On the curved head the eye is measured across and up, a little turned out at its corner.
    let r = vec3f(x, q.yz) - vec3f(0.080, 0.012, 0.135);
    let ex = dot(r, vec3f(0.80, 0.0, -0.60));
    let ey = r.y - 0.22 * ex;
    let arc = pow(max(1.0 - ex * ex / (0.049 * 0.049), 0.0), 0.6);
    let low_lid = -0.030 * mix(0.75, 1.0, open) * arc;
    let eye = max(max(ey - 0.042 * open * arc, low_lid - ey), abs(ex) - 0.049);
    if (open < 0.12) {
        out = paint(out, ink, cut(0.006 - max(abs(ey - low_lid), abs(ex) - 0.049), fine));
    } else {
        out = paint(out, ink, cut(0.009 - eye, fine));
        out = paint(out, params.eyes.rgb, cut(-eye, fine));
        let wide = mix(0.010, 0.029, at(3, 4).x);
        let pupil = (length(vec2f(ex * 0.034 / wide, ey - 0.004)) - 0.034) * wide / 0.034;
        out = paint(out, ink, cut(-pupil, fine) * cut(-eye, fine));
    }
    if (q.z > 0.13) {
        let nose = max(x * 0.80 - (q.y + 0.066) * 0.72, q.y + 0.028 - 0.10 * x);
        out = paint(out, params.nose.rgb, cut(-nose, fine));
    }
    if (q.z > 0.09) {
        let arcs = max(abs(q.y + 0.092 - 13.0 * (x - 0.024) * (x - 0.024)), x - 0.048);
        var mouth = min(arcs, max(x, max(q.y + 0.055, -0.090 - q.y)));
        if (jaw > 0.05) { mouth = mouth_at(q); }
        out = paint(out, ink, cut(0.005 - mouth, fine));
    }
    return out;
}

@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let unit = 1.0 / params.size;
    here = vec2f(v.uv.x * pn.resolution.x / pn.resolution.y, 1.0 - v.uv.y) * unit;
    px = unit * pn.texel.y;
    var out = vec4f(0.0);
    if (params.guide != 0u) { out = guides(here, px); }
    let is_flat = params.style == style_flat_line;
    let contour = max(params.outline, 1.2 * px);
    let pen = select(max(0.6 * params.outline, 0.8 * px), contour, is_flat);
    let box = at(4, 0);
    let margin = 0.12 + contour + pen;
    if (at(4, 1).x < 0.5 || any(here < box.xy - margin) || any(here > box.zw + margin)) { return out; }
    skull = at(3, 0);
    f = at(3, 1).xyz;
    u = at(3, 2).xyz;
    s = at(3, 3).xyz;
    jaw = at(3, 3).w;
    ahead = at(3, 10).xyz;
    if (is_flat) { turn_head(); }
    pix = vec2i(v.pos.xy);

    let g = seen(vec2f(0.0));
    let id = id_of(g);
    let cover = sat(1.0 - g.y / px);
    let ink = params.ink.rgb;
    let line = params.outline_color;
    if (is_flat) {
        out = paint(out, line.rgb, sat(0.5 - (g.y - contour) / px) * line.a);
    } else {
        out = paint(out, line.rgb, sat(0.5 - (g.y - pen - contour) / px) * line.a);
        out = paint(out, ink, 0.5 - (g.y - pen) / px);
    }
    if (cover > 0.0) {
        let p = vec3f(here, g.x);
        var c = params.body.rgb;
        if (!is_flat) {
            let light = floor(g.w / 4096.0);
            let white = (g.w - light * 4096.0) / 4095.0 * 2.0 - 1.0;
            c = mix(c, params.shadow.rgb, params.shade * cut(0.02 - (light / 4095.0 * 2.0 - 1.0), 0.03));
            c = mix(c, params.white.rgb, cut(white, 0.03) * select(params.bib, params.muzzle, id == 8));
            if (id <= 4) {
                let high = select(params.socks_front, params.socks_hind, id < 3);
                let sock = select(2.75 - 1.4 * high, 2.6 - 1.3 * high, id < 3);
                c = mix(c, params.white.rgb, cut(along_of(g) - sock, 0.02) * step(0.01, high));
            }
        }
        if (id == 5) {
            c = mix(c, select(params.white.rgb, line.rgb, is_flat), params.tail_tip * cut(along_of(g) - 0.82, 0.008));
        }
        if (id == 9) { c = mix(c, params.ear_inside.rgb, along_of(g)); }
        if (id <= 4) {
            if (is_flat && along_of(g) > 2.4) {
                // Toes: two short bars on each paw.
                let b = at(1, (id - 1) * 4 + 3);
                let r = p - b.xyz;
                let x = dot(r, ahead) / b.w;
                let t = max(min(abs(x + 0.15), abs(x + 1.15)) * b.w - 0.0105, max(r.y - 0.25 * b.w, -r.y - 2.0 * b.w));
                c = mix(c, ink, sat(0.5 - t / px) * smoothstep(0.35, 0.6, abs(ahead.x)));
            }
            c *= 1.0 - params.far_legs * (1.0 - at(2, (id - 1) * 4).w);
        }
        if (id < 10) { c = mix(c, ink, lines(g, pen)); }
        if (is_flat) { c = mix(c, line.rgb, collar_share()); }
        if (id == 11) {
            let r = here - bell_at().xy;
            c = mix(ink, params.eyes.rgb, sat(0.5 - (length(r) - 0.033) / px));
            c = mix(c, ink, sat(0.5 - max(abs(r.x) - 0.006, max(r.y - 0.004, -r.y - 0.034)) / px));
        }
        out = paint(out, c, cover);
        if (id == 8) {
            let q = in_head(p);
            if (is_flat) { out = plain_face(out, q); } else { out = poster_face(out, q); }
        }
    }
    if (is_flat && params.whiskers != 0u) { out = paint(out, line.rgb, bars(0.42 * contour)); }
    return out;
}
