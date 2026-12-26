// Where the cat's body and paws are, worked out from the timetable of plan.wgsl alone: nothing is
// remembered from frame to frame, so a moment of the show always gives the same picture.
//
// The body is worked out at 48 moments round now, 20 ms apart. pose.wgsl smooths over them, lets
// the head look at the moments ahead and the tail follow the ones behind.
//
// Lengths are in cat heights. `u` runs along the cat's heading from the middle between the paws.
//
// in0: the timetable
// Out, a column per moment, NOW is column 36:
//   row 0: x of the middle, heading (0 right, pi/2 towards the audience, pi left), chest u, chest y
//   row 1: pelvis u, pelvis y, bend of the spine (up), pitch of the trunk's front half
//   row 2: head from the chest: u, y; pitch, turn (0 ahead, 1 at the audience, below 0 away)
//   row 3: tail: angle at its root from straight back (up), curl, sway, lies on the ledge 0..1
//   row 4: eyelids closed 0..1, ears back 0..1, ledge height, speed of the walk
// Now only, column by paw (left hind, right hind, left fore, right fore):
//   row 5: x, y, z towards the audience, 1 while it stands
//   row 6: heel or forearm down 0..1, toes down 0..1 while in the air, raised to the face 0..1,
//          stretched out on its side 0..1
//   row 5, columns 4 to 7: where a raised paw is on the head: to its left, to the crown, to the nose
//          (in head sizes), and how far it is there 0..1
//   row 6, columns 4: chest rolled on its side 0..1, tilt of the head, shift of the head to its left,
//          what it does while it waits, by the numbers of `act` and 12 for a loaf; -1: under way
// Now only:
//   row 7: 0: stop, seconds late there, 1 fading after a landing, kind of the move
//          1: shown, round, seconds into the round, beat of 4 s (0..4)
//          2: the stop's ledge: left, right, height, 1
//          3: pupils 0 slits..1 round, content 0..1, mouth open 0..1, rolled on its side 0..1
//
// @dispatch 48
// @param clock float = -1 -1..600 -- seconds since the start, from a chan.clock; below 0: the show time
// @param beats float = -1 -1..1200 -- beats since the start, from a beat tracker; replaces clock; below 0: off
// @param bpm float = 120 20..300 -- beats per minute, to turn beats into seconds
// @param seed int = 1 0..1000 -- another number gives other glances and other ideas while the cat waits

const REST: i32 = 0;
const WALK: i32 = 1;
const TURN: i32 = 2;
const LEAP: i32 = 3;
const CLIMB: i32 = 4;
const DROP: i32 = 5;
const AWAY: i32 = 6;

const NOW: i32 = 36;
const STEP: f32 = 0.02;
const PI: f32 = 3.14159265;
const GRAVITY: f32 = 17.0;
const TRUNK: f32 = 0.47;

struct Body {
    a: vec4f, // chest u, y; pelvis u, y (above the ledge)
    h: vec4f, // head u, y from the chest; pitch, turn
    t: vec4f, // tail
    e: vec4f, // bend of the spine, eyelids, ears back, speed
}

struct State { b: Body, x: f32, y: f32, turn: f32 }

struct Move { t0: f32, len: f32, kind: i32, d: f32, p: vec4f, s0: f32, s1: f32, hurry: f32, stop: i32, k: vec4f, edge: vec4f }

// The paws, filled by the moves: x along the wall, y, z towards the audience, 1 while standing.
var<private> paw: array<vec4f, 4>;
var<private> toe: array<vec4f, 4>;
// On the head: the raised paws.
var<private> face: array<vec4f, 4>;
// Chest rolled on its side, tilt of the head, shift of the head; what it does while it waits.
var<private> lean: vec4f = vec4f(0.0, 0.0, 0.0, -1.0);
// How far each ear is folded forward by a paw: right, left.
var<private> fold: vec2f = vec2f(0.0);
var<private> lap: i32;
var<private> mood: vec4f = vec4f(0.35, 0.2, 0.0, 0.0);

fn sat(v: f32) -> f32 { return clamp(v, 0.0, 1.0); }
fn soft(v: f32) -> f32 { let x = sat(v); return x * x * (3.0 - 2.0 * x); }
fn softer(v: f32) -> f32 { let x = sat(v); return x * x * x * (x * (x * 6.0 - 15.0) + 10.0); }
// 0 to 1 while t goes from a to b.
fn part(a: f32, b: f32, t: f32) -> f32 { return sat((t - a) / max(b - a, 1e-4)); }
fn along(v: f32) -> vec2f { return vec2f(cos(v), sin(v)); }
fn turned(p: vec2f, v: f32) -> vec2f { let c = along(v); return vec2f(p.x * c.x - p.y * c.y, p.x * c.y + p.y * c.x); }

fn rnd(a: i32, b: i32, k: u32) -> f32 {
    return f32(pn_hash(vec3u(bitcast<u32>(a) + 91u * k, bitcast<u32>(b) + 7u, u32(params.seed) + 1000u + k)).x >> 8u) / 16777216.0;
}

fn mixed(a: Body, b: Body, w: f32) -> Body {
    return Body(mix(a.a, b.a, w), mix(a.h, b.h, w), mix(a.t, b.t, w), mix(a.e, b.e, w));
}

// A path from `a` to `b` that leaves with speed `va` and comes in with `vb`, in `len` seconds. The
// speeds are held where they would make it swing past the ends.
fn path(a: vec2f, va: vec2f, b: vec2f, vb: vec2f, len: f32, t: f32) -> vec2f {
    let s = sat(t / len);
    let most = 3.0 * abs(b - a) + 0.02;
    let m0 = clamp(va * len, -most, most);
    let m1 = clamp(vb * len, -most, most);
    let s2 = s * s;
    let s3 = s2 * s;
    return a * (2.0 * s3 - 3.0 * s2 + 1.0) + m0 * (s3 - 2.0 * s2 + s) + b * (3.0 * s2 - 2.0 * s3) + m1 * (s3 - s2);
}

fn bend(a: vec2f, c: vec2f, b: vec2f, w: f32) -> vec2f {
    return mix(mix(a, c, w), mix(c, b, w), w);
}

// ---- Postures. `g`: 0 paws apart as usual, 1 all together on a narrow ledge.

fn gathered(s: f32) -> f32 { return sat(1.0 - (s - 0.12) / 0.38); }

fn standing(s: f32) -> Body {
    let g = gathered(s);
    return Body(vec4f(0.45 - 0.13 * g, 0.815 + 0.05 * g, -0.49 + 0.15 * g, 0.83 + 0.02 * g),
        vec4f(0.36 - 0.06 * g, 0.31 + 0.02 * g, 0.0, 0.16), vec4f(-0.45 + 0.5 * g, 0.30, 0.10, 0.0),
        vec4f(0.02 + 0.13 * g, 0.0, 0.0, 0.0));
}

fn crouching(s: f32) -> Body {
    let g = gathered(s);
    return Body(vec4f(0.30 - 0.08 * g, 0.43, -0.50 + 0.12 * g, 0.47),
        vec4f(0.40, 0.17, 0.0, 0.0), vec4f(-0.10, -0.10, 0.12, 0.0), vec4f(0.09 + 0.08 * g, 0.0, 0.25, 0.0));
}

fn sitting(s: f32) -> Body {
    let g = gathered(s);
    return Body(vec4f(0.08 - 0.02 * g, 0.815, -0.33 + 0.11 * g, 0.235),
        vec4f(0.15, 0.37, 0.02, 0.0), vec4f(0.04, 0.16, 0.10, 1.0), vec4f(0.10, 0.0, 0.0, 0.0));
}

fn lying(s: f32) -> Body {
    let g = gathered(s);
    return Body(vec4f(0.28 - 0.10 * g, 0.27, -0.36 + 0.10 * g, 0.235),
        vec4f(0.27, 0.27, -0.05, 0.0), vec4f(0.02, 0.10, 0.05, 1.0), vec4f(0.10, 0.0, 0.0, 0.0));
}

fn asleep(s: f32) -> Body {
    var b = lying(s);
    b.h = vec4f(0.42, -0.02, -0.26, 0.12);
    b.e = vec4f(0.12, 1.0, 0.10, 0.0);
    return b;
}

// Forepaws far ahead, chest down, rump up.
fn bowing() -> Body {
    return Body(vec4f(0.50, 0.37, -0.50, 0.90), vec4f(0.33, 0.20, 0.30, 0.0),
        vec4f(0.85, 0.55, 0.05, 0.0), vec4f(-0.10, 0.75, 0.45, 0.0));
}

// The back up, paws together.
fn arching(s: f32) -> Body {
    var b = standing(s);
    b.a = vec4f(0.30, 0.84, -0.32, 0.86);
    b.h = vec4f(0.33, 0.10, -0.45, 0.0);
    b.t = vec4f(1.15, 0.25, 0.05, 0.0);
    b.e = vec4f(0.34, 0.8, 0.45, 0.0);
    return b;
}

// ---- Paws

fn fore(i: i32) -> bool { return i > 1; }
fn side(i: i32) -> f32 { return select(-1.0, 1.0, (i & 1) == 1); }

// Where paw i stands from the middle, for a cat at ease. The two of a pair stand a little apart.
fn home(i: i32, s: f32) -> f32 {
    let g = gathered(s);
    let apart = 0.075 * side(i) * (1.0 - g);
    return select(-s - 0.02 + apart, s - 0.08 - apart, fore(i));
}

fn place(x: f32, u: f32, across: f32, heading: f32) -> vec2f {
    return vec2f(x + u * cos(heading) - across * sin(heading), u * sin(heading) + across * cos(heading));
}

fn put_paw(i: i32, x: f32, y: f32, u: f32, across: f32, heading: f32, stands: f32) {
    let p = place(x, u, across, heading);
    paw[i] = vec4f(p.x, y, p.y, stands);
}

const ACROSS: f32 = 0.11;

// All four at their places.
fn paws_home(x: f32, y: f32, s: f32, heading: f32) {
    for (var i = 0; i < 4; i++) {
        put_paw(i, x, y, home(i, s), ACROSS * side(i), heading, 1.0);
        toe[i] = vec4f(0.0);
    }
}

// A step from u0 to u1 while w goes from 0 to 1.
fn step_paw(i: i32, x: f32, y: f32, u0: f32, u1: f32, w: f32, high: f32, heading: f32) {
    let up = w > 0.0 && w < 1.0;
    put_paw(i, x, y + high * sin(PI * soft(w)), mix(u0, u1, softer(w)), ACROSS * side(i), heading, select(1.0, 0.0, up));
    toe[i] = vec4f(0.0, select(0.0, sin(PI * w), up), 0.0, 0.0);
}

// ---- Looks

// A glance: held, then a quick turn to the next. `every` seconds each.
fn glance(t: f32, every: f32, stop: i32, k: u32) -> vec2f {
    let at = t / every;
    let i = i32(floor(at));
    let w = soft((at - floor(at)) * every / 0.26);
    let a = vec2f(rnd(i - 1 + stop * 57, lap, k), rnd(i - 1 + stop * 57, lap, k + 1u));
    let b = vec2f(rnd(i + stop * 57, lap, k), rnd(i + stop * 57, lap, k + 1u));
    return mix(a, b, w);
}

// From two random numbers: where to look. Mostly ahead, now and then at the audience or away.
fn look_at(r: f32) -> f32 {
    if (r < 0.40) { return 0.20; }
    if (r < 0.60) { return 0.45; }
    if (r < 0.85) { return 1.0; }
    return -0.35;
}

fn look(t: f32, every: f32, stop: i32, k: u32) -> vec2f {
    let at = t / every;
    let i = i32(floor(at));
    let w = soft((at - floor(at)) * every / 0.30);
    let r0 = vec2f(rnd(i - 1 + stop * 57, lap, k), rnd(i - 1 + stop * 57, lap, k + 1u));
    let r1 = vec2f(rnd(i + stop * 57, lap, k), rnd(i + stop * 57, lap, k + 1u));
    let a = vec2f(look_at(r0.x), (r0.y - 0.45) * 0.75);
    let b = vec2f(look_at(r1.x), (r1.y - 0.45) * 0.75);
    return mix(a, b, w);
}

fn bend3(a: vec3f, c: vec3f, b: vec3f, w: f32) -> vec3f {
    return mix(mix(a, c, w), mix(c, b, w), w);
}

fn blink(t: f32) -> f32 {
    let at = t / 2.9;
    let i = i32(floor(at));
    let s = (at - floor(at)) * 2.9 - 0.4 - 1.9 * rnd(i, lap, 31u);
    let one = 1.0 - sat(abs(s) / 0.085);
    // Now and then twice.
    let two = (1.0 - sat(abs(s - 0.27) / 0.085)) * step(0.7, rnd(i, lap, 32u));
    return soft(max(one, two) * 1.6);
}

// A wide yawn: the head goes up and back, the mouth opens, the eyes close. `t` from its start; 2.6 s.
fn yawn(b: ptr<function, Body>, t: f32) {
    let open = soft(part(0.15, 0.95, t)) * (1.0 - soft(part(1.65, 2.05, t)));
    let bow = soft(part(0.0, 0.8, t)) * (1.0 - soft(part(1.7, 2.5, t)));
    (*b).h += vec4f(-0.05, 0.03, 0.42 + 0.03 * sin(t * 17.0) * open, 0.10) * bow;
    (*b).a.y += 0.02 * bow;
    (*b).e.y = max((*b).e.y, soft(part(0.35, 0.9, t)) * (1.0 - soft(part(1.8, 2.3, t))));
    (*b).e.z = max((*b).e.z, 0.65 * open);
    mood.z = open;
}

// ---- Moves

// Seconds an action needs at least, getting down and up included. plan.wgsl has the same numbers.
const LOAF: i32 = 12;

fn least(act: i32) -> f32 {
    switch act {
        case 1: { return 3.2; }
        case 3: { return 8.0; }
        case 4: { return 9.0; }
        case 5: { return 3.6; }
        case 6: { return 2.4; }
        case 8: { return 5.0; }
        case 9: { return 6.5; }
        case 10: { return 10.5; }
        case 11: { return 7.5; }
        case 12: { return 6.0; }
        default: { return 0.0; }
    }
}

// Actions that go on for as long as the stay lasts. The others are followed by a new idea.
fn whole(act: i32) -> bool { return act == 1 || act == 3 || act == 4 || act == 9 || act == 10; }

// How much the cat likes an action when it has `len` seconds. 0: it does not fit.
fn likes(act: i32, len: f32, s: f32) -> f32 {
    if (len < least(act) || (act == 10 && s < 0.45)) { return 0.0; }
    switch act {
        case 1: { return select(1.2, 0.5, len > 9.0); }
        case 2: { return select(0.0, select(0.6, 2.0, len < 3.2), len < 6.0); }
        case 3: { return 2.0; }
        case 4: { return 1.6; }
        case 5: { return select(0.0, 0.8, len < 8.0); }
        case 6: { return select(0.0, 1.0, len < 6.0); }
        case 8: { return select(0.4, 1.0, len < 9.0); }
        case 9: { return 1.0; }
        case 10: { return 2.2; }
        case 11: { return 1.5; }
        case 12: { return 1.2; }
        default: { return 0.0; }
    }
}

fn idea(r: f32, len: f32, s: f32) -> i32 {
    var all = 0.0;
    for (var a = 1; a <= LOAF; a++) { all += likes(a, len, s); }
    var left = r * all;
    for (var a = 1; a <= LOAF; a++) {
        let w = likes(a, len, s);
        if (w > 0.0 && left < w) { return a; }
        left -= w;
    }
    return 2;
}

// The way of the paw in one stroke: up beside the cheek, and back to the mouth. `over`: behind the
// ear and forward across it.
fn stroke_at(over: bool, q: f32) -> vec3f {
    var p = array<vec3f, 8>(vec3f(0.030, -0.135, 0.225), vec3f(0.200, -0.090, 0.190), vec3f(0.235, -0.060, 0.090), vec3f(0.230, -0.030, 0.030),
        vec3f(0.228, -0.015, 0.070), vec3f(0.205, -0.010, 0.140), vec3f(0.130, -0.075, 0.225), vec3f(0.030, -0.135, 0.225));
    if (over) {
        p[1] = vec3f(0.250, -0.070, 0.180);
        p[2] = vec3f(0.310, 0.050, 0.000);
        p[3] = vec3f(0.215, 0.175, -0.150);
        p[4] = vec3f(0.150, 0.225, -0.050);
        p[5] = vec3f(0.168, 0.185, 0.115);
        p[6] = vec3f(0.150, 0.020, 0.275);
    }
    let x = clamp(q, 0.0, 1.0) * 7.0;
    let i = i32(min(floor(x), 6.0));
    let w = x - f32(i);
    let a = p[max(i - 1, 0)];
    let b = p[i];
    let c = p[i + 1];
    let d = p[min(i + 2, 7)];
    return b + 0.5 * w * (c - a + w * (2.0 * a - 5.0 * b + 4.0 * c - d + w * (3.0 * (b - c) + d - a)));
}

// Washing: licks the paw, wipes ear and face with it in strokes, licks again; now and then the other
// paw. Its places are on the head. `t` of `all` seconds. Returns the paw.
fn wash(b: ptr<function, Body>, t: f32, all: f32, near: i32, who: i32) -> i32 {
    let n = max(round(all / 5.6), 1.0);
    let one = all / n;
    let j = i32(clamp(floor(t / one), 0.0, n - 1.0));
    let s = t - f32(j) * one;
    let other = rnd(who * 57 + j, lap, 61u) > 0.62 && j > 0;
    let was_other = rnd(who * 57 + j - 1, lap, 61u) > 0.62 && j > 1;
    let will_other = rnd(who * 57 + j + 1, lap, 61u) > 0.62;
    let last = j == i32(n) - 1;
    let i = select(near, 5 - near, other);
    // Up at the start, down at the end, unless the same paw goes on.
    var up = 1.0;
    if (j == 0 || other != was_other) { up = min(up, part(0.0, 0.65, s)); }
    if (last || other != will_other) { up = min(up, 1.0 - part(one - 0.60, one, s)); }
    let busy = soft(part(0.0, 0.5, t)) * (1.0 - soft(part(all - 0.5, all, t)));
    let from_s = 0.55;
    let to_s = one - 0.55;
    // The first part licks, the rest are strokes of about a second.
    let licking = (to_s - from_s) * mix(0.34, 0.50, rnd(who * 57 + j, lap, 62u));
    let wiping = to_s - from_s - licking;
    let strokes = max(round(wiping / 1.35), 1.0);
    let x = (s - from_s - licking) / wiping * strokes;
    let wipe = x > 0.0 && x < strokes;
    let q = fract(max(x, 0.0));
    let m = min(floor(max(x, 0.0)), strokes - 1.0);
    let k = side(i);
    // The first strokes go over the cheek, the later half over the ear.
    let over = m >= floor(strokes * 0.5);
    let far = select(0.45, 1.0, over);
    var spot = stroke_at(false, 0.0);
    var press = 0.0;
    let nod = sin(2.0 * PI * 1.55 * (s - from_s)) * soft((s - from_s) / 0.3) * soft((from_s + licking - s) / 0.3);
    if (wipe) {
        let v = mix(q, soft(q), 0.6);
        spot = stroke_at(over, v);
        // The ear gives way: it folds forward under the paw and springs up behind it.
        if (over) {
            let back = part(0.875, 0.99, v);
            let bent = soft(part(0.39, 0.57, v)) * (1.0 - soft(back)) - 0.10 * sin(PI * back) * back;
            fold = select(vec2f(bent, 0.0), vec2f(0.0, bent), k > 0.0);
        }
        press = soft(part(0.22, 0.45, q)) * (1.0 - soft(part(0.80, 1.0, q)));
    } else {
        spot += vec3f(0.0, -0.034 * nod, 0.016 * nod);
    }
    (*b).h = mix((*b).h, vec4f(0.195, 0.255 + 0.022 * nod, -0.42 + 0.17 * nod - 0.16 * press, 0.24), busy);
    (*b).e.y = mix((*b).e.y, select(0.55, 0.60 + 0.40 * press, wipe), busy);
    (*b).e.z = mix((*b).e.z, 0.15, busy);
    lean.y = k * 0.30 * press;
    mood.z = 0.16 * soft(nod * 2.0) * busy;
    let lift = soft(up);
    let from_p = vec2f(0.215 - 0.035 * k, 0.0);
    let own = bend(from_p, vec2f(0.46, 0.30), vec2f((*b).a.x + (*b).h.x + 0.23, (*b).a.y + (*b).h.y - 0.22), lift);
    put_paw(i, 0.0, own.y, own.x, ACROSS * k, 0.0, select(0.0, 1.0, up <= 0.0));
    face[i] = vec4f(spot.x * k, spot.yz, soft(part(0.35, 1.0, up)));
    toe[i] = vec4f(0.0, lift, soft(part(0.25, 0.9, up)), 0.0);
    return i;
}

// Scratching: the weight on the other hip, a hind foot behind the ear, quick strokes in bursts; then
// a look at the foot or a lick. `t` of `all` seconds.
fn scratch(b: ptr<function, Body>, t: f32, all: f32, i: i32, who: i32) {
    let after = select(0.25, 1.9, rnd(who, lap, 63u) < 0.65);
    let licks = rnd(who, lap, 64u) < 0.5;
    let from_s = 0.95;
    let to_s = min(all - 0.95 - after, from_s + 7.0);
    let end = to_s + after;
    let up = min(part(0.10, from_s, t), 1.0 - part(end, end + 0.75, t));
    let w = soft(up);
    let k = side(i);
    // Bursts of about eight strokes.
    let every = (to_s - from_s) / max(round((to_s - from_s) / 1.35), 1.0);
    let x = max(t - from_s, 0.0) % every;
    let burst = soft(x / 0.10) * soft((every * 0.74 - x) / 0.10) * step(from_s, t) * step(t, to_s);
    let stroke = sin(2.0 * PI * 6.6 * x) * burst;
    let look_w = soft(part(to_s - 0.05, to_s + 0.45, t)) * w;
    let nod = select(0.0, sin(2.0 * PI * 1.7 * (t - to_s - 0.5)) * soft((t - to_s - 0.5) / 0.2) * soft((end - t) / 0.2), licks && after > 1.0);

    // It curls towards the foot.
    var curled = *b;
    curled.a = vec4f(0.060, 0.700, -0.285, 0.245);
    curled.h = vec4f(0.170, 0.195 + 0.006 * stroke, -0.18, 0.10);
    curled.e = vec4f(0.150, mix(0.55, 0.95, burst), 0.15, 0.0);
    var after_it = curled;
    after_it.h = vec4f(0.185, 0.205 + 0.012 * nod, select(-0.45, -0.60 + 0.10 * nod, licks), 0.42);
    after_it.e = vec4f(0.150, select(0.05, 0.45, licks), 0.0, 0.0);
    *b = mixed(*b, mixed(curled, after_it, look_w), w);
    lean.y = k * mix(0.84, 0.15, look_w) * w;
    lean.z = k * mix(0.10, 0.03, look_w) * w;
    mood.y = mix(mood.y, 0.8, w);

    // Behind the ear, which it pushes forward.
    let ear = vec3f(0.232 + 0.004 * stroke, 0.085 + 0.055 * stroke, -0.158 + 0.015 * stroke);
    let bent = (0.50 + 0.10 * stroke) * soft(part(0.45, 0.85, up)) * (1.0 - soft(part(0.35, 0.95, look_w)));
    fold = select(vec2f(bent, 0.0), vec2f(0.0, bent), k > 0.0);
    let front = select(vec3f(0.06, -0.12, 0.36), vec3f(0.03, -0.135 - 0.02 * nod, 0.245), licks);
    let spot = mix(ear, front, look_w) + vec3f(0.14, -0.02, 0.05) * sin(PI * look_w);
    let u0 = -0.09 + 0.03 * k;
    let own = bend(vec2f(u0, 0.0), vec2f(0.08, 0.22), vec2f(0.10, 0.80), w);
    put_paw(i, 0.0, own.y, own.x, k * (ACROSS + 0.14 * sin(PI * 0.6 * w)), 0.0, select(0.0, 1.0, up <= 0.0));
    face[i] = vec4f(spot.x * k, spot.yz, soft(part(0.35, 1.0, up)));
    toe[i] = vec4f(1.0 - soft(up / 0.35), 0.0, soft(part(0.10, 0.8, up)), 0.0);
}

// A paw set by `wash` or `scratch` goes from its place round 0 to the cat's.
fn to_cat(i: i32, o: State) {
    let p = place(o.x, paw[i].x, paw[i].z, o.turn);
    paw[i] = vec4f(p.x, o.y + paw[i].y, p.y, paw[i].w);
}

const OVER_IN: f32 = 2.5; // seconds from lying to stretched out on the side
const OVER_OUT: f32 = 2.1; // and back on its chest

fn rest(m: Move, time: f32) -> State {
    var o: State;
    o.x = m.p.x;
    o.y = m.p.y;
    o.turn = select(PI, 0.0, m.d > 0.0);
    let s = m.s0;
    let stand = standing(s);
    var act = i32(m.k.x);
    // A long stay is a row of shorter ones, each with an idea of its own.
    var len = m.len;
    var t = time;
    var piece = 0;
    if (!whole(act) && len > 21.0) {
        let n = max(round(len / 14.0), 1.0);
        let one = len / n;
        piece = i32(min(floor(t / one), n - 1.0));
        t -= f32(piece) * one;
        len = one;
    }
    let who = m.stop + 131 * piece;
    let r = rnd(who, lap, 1u);
    if (act == 0) { act = idea(r, len, s); }
    // What does not fit into the stay gives way to the nearest thing that does.
    let short = len < least(act) - 0.05;
    if ((act == 10 && (short || s < 0.45)) || (act == 4 && short)) { act = select(1, LOAF, len >= least(LOAF)); }
    if ((act == 3 || act == 8 || act == 11 || (act == 9 && len < 4.6)) && len < least(act) - 0.05) { act = 1; }
    if (act == 1 && len < least(1)) { act = 2; }

    lean.w = f32(act);

    // Before it strikes at something it stalks it: low, the rump up and wiggling.
    var stalk = 0.0;
    let lurks = act == 9 && len > 8.6;
    if (lurks) {
        stalk = soft(part(0.05, 0.55, t)) * (1.0 - soft(part(2.0, 2.5, t)));
        t -= 2.1;
        len -= 2.1;
    }

    // How deep in the posture: 0 stands, 1 sits or lies.
    var into = 0.95;
    var out = 0.8;
    let flat_out = act == 4 || act == 10 || act == LOAF;
    if (flat_out) { into = 1.7; out = 1.25; }
    let squeeze = min(1.0, len * 0.72 / (into + out));
    into *= squeeze;
    out *= squeeze;
    let w_in = part(0.0, into, t);
    let w_out = part(len - out, len, t);
    let low = softer(w_in) * (1.0 - softer(w_out));

    let around = look(max(t, 0.0), 1.55, who, 11u);
    let ends = soft(t / 0.35) * soft((len - t) / 0.35);
    var b = stand;
    b.h += vec4f(0.0, 0.02, around.y, around.x) * vec4f(ends, ends, ends, ends);
    // Weight from one side to the other, slowly.
    let ease = sin(t * 1.1 + 6.0 * r) * 0.012 * ends;
    b.a += vec4f(ease, 0.0, ease, 0.004 * sin(t * 1.9) * ends);

    if (act == 7) {
        b = stand;
    } else if (act == 6) {
        // At the audience, with a slow blink: a cat's smile.
        let w = soft(part(0.05, 0.5, t)) * soft((len - t) / 0.45);
        b = stand;
        b.h += vec4f(-0.03, 0.03, 0.02 + 0.05 * sin(t * 0.9), 0.97) * w;
        let mid = clamp(len * 0.5, 0.9, 2.2);
        b.e.y = soft(part(mid - 0.35, mid, t)) * (1.0 - soft(part(mid + 0.35, mid + 0.75, t)));
        b.t = mix(stand.t, vec4f(0.95, 0.5, 0.2, 0.0), w);
    } else if (act == 5) {
        // Room ahead for the bow, else it arches its back.
        let bow = m.k.y > s + 0.36;
        let whole = min(len, 3.6);
        let w = softer(part(0.0, whole * 0.36, t)) * (1.0 - softer(part(whole * 0.70, whole, t)));
        var far = arching(s);
        if (bow) { far = bowing(); }
        let late = soft((t - whole) / 0.5);
        b = mixed(stand, b, late);
        b = mixed(b, far, w);
        // It strains a little at the deepest point.
        b.a.y += 0.010 * sin(t * 21.0) * w * w * 0.5;
        if (bow) {
            for (var i = 0; i < 4; i++) {
                let u0 = home(i, s);
                if (fore(i)) {
                    let k = 0.10 * f32(i - 2);
                    let go = part(whole * (0.04 + k), whole * (0.19 + k), t) - part(whole * (0.74 + k), whole * (0.88 + k), t);
                    step_paw(i, o.x, o.y, u0, u0 + 0.33, go, 0.07, o.turn);
                } else {
                    step_paw(i, o.x, o.y, u0, u0, 0.0, 0.0, o.turn);
                }
            }
            o.b = b;
            return o;
        }
    }

    mood = vec4f(0.35, 0.2 + 0.3 * low, 0.0, 0.0);
    if (act == 6) { mood.y = 0.2 + 0.45 * ends; }
    if (act == 1 || act == 3 || act == 4 || act >= 8) {
        let g = gathered(s);
        let hold = t - into;
        let still = len - into - out;
        let near = select(2, 3, m.d > 0.0);
        let r_out = hold - (still - OVER_OUT);
        // To scratch it sits half turned to the audience, so the leg shows.
        let straight = o.turn;
        let aslant = select(straight, mix(straight, 0.5 * PI, 0.72), act == 11);
        o.turn = mix(straight, aslant, low);
        // The paws: the hind ones come forward, the fore ones back; and out again.
        for (var i = 0; i < 4; i++) {
            let u0 = home(i, s);
            var u1 = select(-0.09 + 0.03 * side(i), 0.215 - 0.035 * side(i), fore(i));
            if (flat_out) { u1 = select(-0.10 + 0.03 * side(i), 0.50 - 0.25 * g - 0.04 * side(i), fore(i)); }
            if (act == LOAF && fore(i)) { u1 = 0.30 - 0.06 * g - 0.02 * side(i); }
            if (!flat_out && g > 0.5) { u1 = select(-0.03, 0.17, fore(i)); }
            let order = array<f32, 4>(0.30, 0.48, 0.02, 0.18);
            let a0 = order[i];
            let go = part(a0, a0 + 0.36, w_in) - part(0.62 - a0, 0.98 - a0, w_out);
            step_paw(i, o.x, o.y, u0, u1, go, 0.06, straight);
            if (act == 11) {
                let spot = mix(place(o.x, u0, ACROSS * side(i), straight), place(o.x, u1, ACROSS * side(i), aslant), softer(go));
                paw[i].x = spot.x;
                paw[i].z = spot.y;
            }
            if (!fore(i)) { toe[i].x = low; }
            // The forearms of a lying cat rest on the ledge.
            if (fore(i) && flat_out) { toe[i].x = low; }
        }
        var down = sitting(s);
        if (flat_out) { down = lying(s); }
        if (act == 4) {
            let nod = soft(part(0.4, 1.9, hold)) * (1.0 - soft(part(still - 1.0, still - 0.1, hold)));
            var awake = down;
            awake.h += vec4f(0.0, 0.0, around.y * 0.4, around.x) * soft(hold / 0.5) * soft((still - hold) / 0.4);
            down = mixed(awake, asleep(s), nod);
            // Breath.
            let breath = sin(hold * 2.0 * PI * 0.33);
            down.e.x += 0.022 * breath;
            down.a.y += 0.008 * breath;
        } else if (act == LOAF) {
            // Paws tucked under, eyes half closed, a slow look round.
            let live = soft(hold / 0.6) * soft((still - hold) / 0.5);
            let gaze = look(max(t, 0.0), 2.4, who, 21u);
            down.h += vec4f(-0.04, -0.02, 0.4 * gaze.y, 0.8 * gaze.x) * live;
            down.e.y = 0.50 * soft(part(0.5, 1.6, hold)) * live;
            down.e.x += 0.012 * sin(hold * 2.0) * live;
            mood.y = mix(mood.y, 1.0, live);
        } else if (act == 10) {
            // From its chest onto one hip: the hind legs come out first, then the shoulder goes over
            // and the forelegs follow. Back: the shoulder first, the hind legs under it, up.
            let p_in = hold / 1.2;
            let p_out = r_out / 1.2;
            let live = soft((hold - OVER_IN + 0.4) / 0.6) * soft((0.1 - r_out) / 0.5);
            let hip = softer(part(0.05, 1.15, p_in)) * (1.0 - softer(part(0.55, 1.50, p_out)));
            let rib = softer(part(0.85, 1.90, p_in)) * (1.0 - softer(part(0.0, 0.85, p_out)));
            let gaze = look(max(t, 0.0), 2.6, who, 21u);
            // Once it stretches all it has, and with time it lays its head down.
            let mine = still - OVER_IN - OVER_OUT;
            let x = hold - OVER_IN;
            let far = soft(part(0.5, 1.3, x)) * (1.0 - soft(part(1.9, 2.8, x)));
            let head = soft(part(3.0, 4.2, x)) * (1.0 - soft(part(mine - 1.3, mine - 0.2, x))) * step(5.2, mine);
            down.a = vec4f(mix(down.a.xy, vec2f(0.31, 0.215), rib), mix(down.a.zw, vec2f(-0.37, 0.195), hip));
            // The weight goes over with a small heave.
            down.a.y += 0.030 * sin(PI * rib) * step(0.001, rib);
            down.a.w += 0.020 * sin(PI * hip);
            down.h = mix(down.h, vec4f(0.27, 0.30, -0.06, 0.45), rib);
            down.h += vec4f(0.0, 0.0, 0.5 * gaze.y, 0.5 * max(gaze.x, 0.0)) * live * (1.0 - head);
            down.h = mix(down.h, vec4f(0.35, 0.10, -0.05, 0.62), head);
            down.e.x = mix(down.e.x, 0.02 + 0.012 * sin(hold * 2.0), 0.5 * (rib + hip));
            down.t.y += (0.40 * glance(max(t, 0.0), 1.5, who, 23u).x) * live;
            down.e.y = max(max(0.45 * soft(part(0.4, 1.9, x)) * live, far), 0.9 * head);
            down.h.z += 0.25 * far;
            down.e.x -= 0.05 * far;
            mood.w = hip;
            mood.y = mix(mood.y, 1.0, rib);
            lean.x = rib;
            lean.y = 0.55 * head * m.d;
            for (var i = 0; i < 4; i++) {
                let k = f32(i & 1);
                var go = 0.0;
                var to = vec3f(0.0);
                let close = side(i) * m.d > 0.0;
                if (fore(i)) {
                    let a0 = select(1.05, 1.30, close);
                    go = part(a0, a0 + 0.80, p_in) - part(select(0.20, 0.05, close), select(0.95, 0.80, close), p_out);
                    to = vec3f(0.82, 0.0, 0.26);
                } else {
                    let a0 = select(0.30, 0.55, close);
                    go = part(a0, a0 + 0.95, p_in) - part(select(0.80, 0.55, close), select(1.70, 1.50, close), p_out);
                    to = vec3f(-0.80, 0.02, 0.30);
                }
                // The upper foreleg rests on the lower one.
                if (close && fore(i)) { to += vec3f(-0.07, 0.10, 0.0); }
                if (close && !fore(i)) { to += vec3f(0.12, 0.125 + 0.02 * sin(hold * 1.7) * live, 0.10); }
                to.x += select(-0.14, 0.12, fore(i)) * far;
                // Out to the side first, then along the ledge.
                let from_p = paw[i].xyz;
                let goal = vec3f(o.x + to.x * m.d, o.y + to.y, to.z);
                let by = vec3f(o.x + select(-0.22, 0.52, fore(i)) * m.d, o.y + 0.13, 0.42);
                if (go > 0.0) {
                    let w = softer(go);
                    paw[i] = vec4f(bend3(from_p, by, goal, w), 0.0);
                    toe[i] = mix(toe[i], vec4f(0.0, select(0.8, 0.8 * sin(PI * w), fore(i)), 0.0, 1.0), w);
                }
            }
        } else {
            let live = soft(hold / 0.4) * soft((still - hold) / 0.4);
            let gaze = look(max(t, 0.0), 1.9, who, 21u);
            down.h += vec4f(0.0, 0.0, gaze.y, gaze.x) * live;
            down.t.y += (0.35 * glance(max(t, 0.0), 1.3, who, 23u).x - 0.10) * live;
            let gape = 0.35 * still - 0.6;
            if (still > 3.0 && (act == 8 || (act == 1 && r > 0.62))) { yawn(&down, hold - gape); }
            if (act == 9) {
                // Something hangs in the air before it: it stares, and strikes at it.
                let w = soft(part(0.1, 0.5, hold)) * (1.0 - soft(part(still - 0.5, still - 0.05, hold)));
                let beat = (hold - 0.7) / 1.15;
                let i = floor(beat);
                let q = (beat - i) * 1.15;
                let blows = floor((still - 1.6) / 1.15);
                let hits = i >= 0.0 && i < blows;
                let up = select(0.0, soft(part(0.0, 0.28, q)) * (1.0 - soft(part(0.66, 1.0, q))), hits);
                let blow = select(0.0, soft(part(0.34, 0.42, q)) * (1.0 - soft(part(0.50, 0.68, q))), hits);
                let aim = 0.5 * sin(i * 2.4);
                down.h = mix(down.h, vec4f(0.20 + 0.03 * blow, 0.36, 0.16 + 0.10 * sin(hold * 2.4), 0.18), w);
                down.a += vec4f(0.05 * blow, 0.03 * up, 0.0, 0.0);
                down.e.y = 0.0;
                down.t.y += 0.5 * sin(hold * 5.0) * w;
                mood = mix(mood, vec4f(1.0, 0.0, 0.0, 0.0), w);
                if (up > 0.0) {
                    let from_p = vec2f(0.215 - 0.035 * side(near), 0.0);
                    let cocked = vec2f(0.36, 0.60 + 0.06 * aim);
                    let at = mix(bend(from_p, vec2f(0.42, 0.25), cocked, up), vec2f(0.74, 0.84 + 0.10 * aim), blow);
                    put_paw(near, o.x, o.y + at.y, at.x, ACROSS * side(near), o.turn, 0.0);
                    toe[near] = vec4f(0.0, up * (1.0 - blow), 0.0, 0.0);
                }
            }
            if (act == 3 && hold > 0.1 && hold < still - 0.1) {
                to_cat(wash(&down, hold - 0.1, still - 0.2, near, who), o);
            }
            if (act == 11 && hold > 0.0 && hold < still) {
                scratch(&down, hold, still, near - 2, who);
                to_cat(near - 2, o);
            }
        }
        b = mixed(stand, down, low);
        if (stalk > 0.0) {
            let q = 2.0 * PI * 3.4 * t;
            let wag = stalk * soft((t + 1.45) / 0.2) * soft((0.0 - t) / 0.2);
            b = mixed(b, crouching(s), stalk);
            b.a += vec4f(0.0, -0.015, 0.012 * sin(q), 0.085 + 0.030 * sin(2.0 * q)) * wag;
            o.turn += 0.17 * sin(q) * wag * m.d;
            b.t.x += 0.30 * sin(q + 1.0) * wag;
            b.t.y += 0.35 * wag;
            b.h.z += 0.12 * stalk;
            b.e.y = 0.0;
            mood.x = mix(mood.x, 1.0, stalk);
            for (var i = 0; i < 2; i++) {
                let up = max(0.0, sin(q) * side(i)) * wag;
                paw[i].y += 0.045 * up;
                if (up > 0.001) { paw[i].w = 0.0; }
            }
        }
    } else {
        paws_home(o.x, o.y, s, o.turn);
    }
    // At rest the ribs still rise under a nearly steady chin.
    if (act == 1 || act == 2 || act == 6 || act == 7) {
        let breath = sin(2.0 * PI * (0.36 * t + r)) * soft(t / 0.8) * soft((len - t) / 0.8);
        b.a.y += 0.010 * breath;
        b.e.x += 0.014 * breath;
        b.h.y -= 0.007 * breath;
    }
    b.e.y = max(b.e.y, blink(max(t, 0.0)) * (1.0 - b.e.y) * (1.0 - stalk));
    // An ear flicks.
    let flick = max(t, 0.0) / 2.3;
    b.e.z += 0.7 * max(0.0, 1.0 - abs((flick - floor(flick)) * 2.3 - 1.0) / 0.09) * step(0.55, rnd(i32(floor(flick)), who, 41u));
    o.b = b;
    return o;
}

struct Gait { reach: f32, swing: f32, first: vec4f, last: f32, high: f32, bob: f32 }

fn walk(m: Move, t: f32) -> State {
    var o: State;
    let way = m.p.z - m.p.x;
    let far = abs(way);
    let speed = far / max(m.len, 0.01);
    o.turn = select(PI, 0.0, m.d > 0.0);
    // Lead with the forepaw set furthest back. Its hind paw can then
    // step into the space it vacates, even on a one-stride walk.
    let walking = speed <= 2.5;
    var g = Gait(1.05, 0.40, vec4f(0.30, 0.80, 0.50, 0.0), 0.80, 0.115, 0.020);
    if (speed > 5.6) { g = Gait(4.3, 0.62, vec4f(0.0, 0.09, 0.42, 0.53), 0.53, 0.26, 0.05); }
    else if (!walking) { g = Gait(2.3, 0.50, vec4f(0.0, 0.50, 0.50, 0.0), 0.50, 0.17, 0.03); }
    else {
        // On a narrow ledge the forepaw must leave sooner to make room.
        let tight = max(gathered(m.s0), gathered(m.s1));
        g.first.x += 0.10 * tight;
        g.first.z -= 0.10 * tight;
    }
    let run = soft((speed - 4.5) / 2.0);
    let n = max(select(round(far / g.reach), ceil(far / g.reach), walking), 1.0);
    let whole = n - 1.0 + g.last + g.swing;
    // Gathers speed and slows down again.
    let r = clamp(0.30 / max(m.len, 0.01), 0.06, 0.5);
    let q = sat(t / m.len);
    let v = min(min(q, 1.0 - q) / r, 1.0);
    var w = (q - 0.5 * r) / (1.0 - r);
    if (q < r) { w = q * q / (2.0 * r * (1.0 - r)); }
    if (q > 1.0 - r) { w = 1.0 - (1.0 - q) * (1.0 - q) / (2.0 * r * (1.0 - r)); }
    // The feet start before the body moves and finish after it slows.
    let phase = mix(w, q, select(0.0, 0.65, walking)) * whole;
    o.x = m.p.x + way * w;
    let uneven = m.k.x > 0.5;
    let middle = (m.k.y + m.k.z) * 0.5;
    let climb = m.p.w - m.p.y;
    o.y = m.p.y + select(0.0, climb * soft((o.x - middle) * m.d / 1.1 + 0.5), uneven);
    let s = mix(m.s0, m.s1, soft(w));

    for (var i = 0; i < 4; i++) {
        let start = g.first[i];
        let done = clamp(floor((phase - start - g.swing) + 1.0), 0.0, n); // swings finished
        let begun = clamp(floor((phase - start) + 1.0), 0.0, n);
        let h0 = home(i, m.s0);
        let h1 = home(i, m.s1);
        let up = begun > done;
        let p = select(0.0, sat((phase - (done + start)) / g.swing), up);
        // It stands so that the body is over it half way through.
        var c = vec2f(done, done + 1.0);
        var spot = vec2f(0.0);
        for (var k = 0; k < 2; k++) {
            let j = c[k];
            var at = way * sat((j - 0.5 + start + g.swing * 0.5) / whole);
            if (j < 0.5) { at = 0.0; }
            if (j > n - 0.5) { at = way; }
            var offset = mix(h0, h1, at / select(way, 1.0, far < 1e-4));
            // Stagger the pairs at rest only. In motion both sides track
            // under the shoulders and hips, clear of the other pair.
            if (walking && j > 0.5 && j < n - 0.5) { offset = select(-0.50, 0.46, fore(i)); }
            var u = m.p.x + at + m.d * offset;
            // Not into the gap: on the nearer edge.
            if (uneven && j > 0.5 && j < n - 0.5 && (u - m.k.y) * m.d > -0.06 && (u - m.k.z) * m.d < 0.06 && (m.k.z - m.k.y) * m.d > 0.0) {
                u = select(m.k.y - 0.06 * m.d, m.k.z + 0.06 * m.d, (u - middle) * m.d > 0.0);
            }
            spot[k] = u;
        }
        var ground = vec2f(m.p.y);
        if (uneven) {
            if ((spot.x - middle) * m.d > 0.0) { ground.x = m.p.w; }
            if ((spot.y - middle) * m.d > 0.0) { ground.y = m.p.w; }
        }
        let px = mix(spot.x, spot.y, softer(p));
        let rise = max(ground.y - ground.x, 0.0);
        // Lift early, then roll the toes level before taking weight.
        let swing = p + 0.16 * p * (1.0 - p);
        let lift = sin(PI * swing);
        let height = g.high * mix(0.6, 1.0, v) * soft(abs(spot.y - spot.x) / 0.45);
        let py = mix(ground.x, ground.y, soft(p * 1.6 - select(0.6, 0.0, rise > 0.0)))
            + (height + 0.35 * abs(ground.y - ground.x)) * lift * lift;
        paw[i] = vec4f(px, py, ACROSS * side(i) * m.d, select(1.0, 0.0, up));
        let curl = soft(p / 0.32) * (1.0 - soft((p - 0.32) / 0.50));
        toe[i] = vec4f(0.0, curl * soft(height / 0.065), 0.0, 0.0);
    }

    var b = standing(s);
    let on_way = soft(phase / 0.5) * soft((whole - phase) / 0.5) * soft(far / 0.65);
    let c1 = 2.0 * PI * phase;
    let trot = soft((speed - 2.3) / 0.8);
    // Shoulders and hips rise over the leg that carries them.
    let two = cos(2.0 * c1 - select(1.9, 2.0 * PI * g.swing, walking));
    let two_h = cos(2.0 * c1 - select(0.4, 0.0, walking));
    b.a.y += on_way * (-0.02 + g.bob * two) * (1.0 - run);
    b.a.w += on_way * (-0.02 + g.bob * two_h) * (1.0 - run);
    // Lower, longer and with its nose ahead.
    b.h = mix(b.h, vec4f(0.41 + 0.05 * trot, 0.24 - 0.05 * trot - g.bob * two * (1.0 - run), 0.0, 0.16), on_way);
    b.h.z += on_way * 0.03 * sin(c1);
    // The gallop: the back closes and opens, front and rear by turns.
    if (run > 0.0) {
        let k = c1 - 2.0 * PI * 0.33;
        let open = -sin(k);
        b.a += run * on_way * vec4f(0.10 * open, -0.10 + 0.085 * cos(k + 0.9), -0.10 * open, -0.08 + 0.10 * cos(k - 2.1));
        b.e.x += run * on_way * (0.09 - 0.14 * open);
        b.h += run * on_way * vec4f(0.02, -0.08 - 0.05 * cos(k + 0.9), 0.0, 0.0);
    }
    let up_tail = vec4f(0.80, 0.34, 0.09, 0.0);
    let run_tail = vec4f(0.18, 0.10, 0.10, 0.0);
    // A few shuffling steps barely lift the tail. Give it time to settle on the approach.
    let carry = soft(t / 0.55) * soft((m.len - t) / 0.70);
    b.t = mix(b.t, mix(up_tail, run_tail, soft((speed - 2.4) / 3.0)), carry);
    b.e = vec4f(b.e.x, blink(t + 0.7), 0.35 * run * on_way, v * speed);
    // Near an uneven step it looks down at it.
    if (uneven) { b.h.z -= 0.35 * soft(1.0 - abs((o.x - middle) * m.d + 0.7) / 0.8) * on_way; }
    o.b = b;
    return o;
}

fn turning(m: Move, t: f32) -> State {
    var o: State;
    o.x = m.p.x;
    o.y = m.p.y;
    let from_a = select(PI, 0.0, m.d > 0.0);
    let to_a = PI - from_a;
    let q = sat(t / m.len);
    o.turn = mix(from_a, to_a, soft(part(0.06, 0.92, q)));
    var b = standing(m.s0);
    let mid = sin(PI * soft(q));
    b.a *= vec4f(1.0 - 0.12 * mid, 1.0 - 0.035 * mid, 1.0 - 0.12 * mid, 1.0 - 0.035 * mid);
    b.h += vec4f(0.02, -0.03, 0.0, 0.0) * mid;
    b.t = mix(b.t, vec4f(0.55, 0.45, 0.15, 0.0), mid);
    b.e.x += 0.05 * mid;
    b.e.y = blink(t + 1.3);
    // Pivot in two steps. The inside forepaw leads, then the opposite hind paw.
    // Each diagonal is back on the ground before the other pair lifts.
    for (var i = 0; i < 4; i++) {
        let inside = side(i) * m.d > 0.0;
        let first = inside == fore(i);
        let a0 = select(0.25, 0.0, first) + select(0.045, 0.0, fore(i));
        let w1 = part(a0, a0 + 0.20, q);
        let w2 = part(a0 + 0.50, a0 + 0.70, q);
        let u = home(i, m.s0);
        let z = ACROSS * side(i);
        let p0 = place(o.x, u, z, from_a);
        let p1 = place(o.x, u * 0.8, z, 0.5 * PI);
        let p2 = place(o.x, u, z, to_a);
        var p = mix(p0, p1, softer(w1));
        if (w2 > 0.0) { p = mix(p1, p2, softer(w2)); }
        let up = (w1 > 0.0 && w1 < 1.0) || (w2 > 0.0 && w2 < 1.0);
        let high = 0.10 * (sin(PI * soft(w1)) + sin(PI * soft(w2)));
        paw[i] = vec4f(p.x, o.y + high, p.y, select(1.0, 0.0, up));
        toe[i] = vec4f(0.0, high * 6.0, 0.0, 0.0);
    }
    o.b = b;
    return o;
}

// Judging the distance: small steps on the spot, the weight goes to and fro, the head up, down and
// to the side, the eyes from the landing place to its own paws and back. Now and then it sinks as
// if to leap and thinks better of it. `t` of `all` seconds. Returns a sway to the side
// and how far it has sunk.
fn judge(b: ptr<function, Body>, t: f32, all: f32, gaze: f32, stop: i32, s0: f32) -> vec2f {
    if (t >= all) { return vec2f(0.0); }
    let live = soft(t / 0.35) * soft((all - t) / 0.30);
    // The false start.
    let middle = all * (0.42 + 0.22 * rnd(stop, lap, 51u));
    let stops_short = all > 2.4 && rnd(stop, lap, 52u) < 0.6;
    let x = t - middle;
    let sink = select(0.0, soft(part(-0.55, -0.12, x)) * (1.0 - soft(part(0.22, 0.75, x))), stops_short);

    let below = sat(-gaze / 0.45);
    // Glances: at the landing place, at the paws, or up on its toes to see better.
    let every = 0.72;
    let at = t / every;
    let turn_w = soft((at - floor(at)) * every / 0.24);
    var view = vec3f(0.0);
    for (var k = 0; k < 2; k++) {
        let j = i32(floor(at)) - 1 + k;
        let r = rnd(stop * 57 + j, lap, 53u);
        let q = rnd(stop * 57 + j, lap, 54u);
        var one = vec3f(gaze, 0.02 * q, 0.16 * (q - 0.35));
        if (r > 0.50) { one = vec3f(gaze + 0.10, 0.105 + 0.04 * q, 0.10 * (q - 0.5)); }
        // Over the edge it cranes further down for that, or looks up and ahead.
        if (r > 0.50 && below > 0.0) { one = mix(one, vec3f(gaze - 0.08, -0.10 - 0.04 * q, 0.0), below); }
        if (r > 0.64 && below > 0.0) { one = mix(one, vec3f(-0.10, 0.20, 0.10 * q), below); }
        if (r > 0.72) { one = vec3f(-0.66 - 0.20 * q, -0.095, 0.22 * q); }
        if (j < 0) { one = vec3f(gaze, 0.0, 0.0); }
        view = mix(view, one, select(1.0, turn_w, k == 1));
    }
    let calm = live * (1.0 - sink);
    let sway = 2.0 * PI * t / 1.25 + 6.0 * rnd(stop, lap, 55u);
    *b = mixed(*b, crouching(s0), max(0.20 * live + 0.05 * live * sin(sway * 0.5), 0.88 * sink));
    (*b).a += vec4f(0.050 * sin(sway), 0.014 * cos(sway), 0.050 * sin(sway), -0.010 * cos(sway)) * calm;
    (*b).h.z = mix((*b).h.z, mix(view.x, gaze, sink), live);
    (*b).h.y += (view.y + 0.024 * sin(2.0 * PI * 1.35 * t)) * calm;
    (*b).h.x += 0.03 * max(-view.y, 0.0) / 0.095 * calm;
    (*b).h.w = mix((*b).h.w, view.z, calm);
    (*b).t.y += 0.25 * sin(sway * 0.5 + 1.0) * live;
    (*b).e.y = 0.0;

    // One forepaw after the other, now and then a hind paw with them, and little rests.
    let slots = max(round(all / 0.36), 1.0);
    let one = all / slots;
    let j = i32(floor(t / one));
    let w = t / one - f32(j);
    let from_t = f32(j) * one - middle;
    let busy = !(stops_short && from_t + one > -0.6 && from_t < 0.8);
    var aside = 0.0;
    if (busy && j > 0 && rnd(stop * 57 + j / 3, lap, 56u) > 0.2) {
        let lift = sin(PI * soft(w));
        let f = 2 + (j & 1);
        let h = rnd(stop * 57 + j, lap, 57u);
        paw[f].y += (0.085 + 0.060 * h) * lift;
        paw[f].w = 0.0;
        toe[f].y = 0.8 * lift;
        (*b).a.y -= 0.010 * lift;
        aside = side(f) * lift;
        if (h > 0.66) {
            let g = 1 - (j & 1);
            paw[g].y += 0.075 * lift;
            paw[g].w = 0.0;
            (*b).a.w += 0.010 * lift;
        }
    }
    return vec2f(0.05 * aside + 0.03 * sin(sway * 0.7) * calm, sink);
}

// Places here run from the take-off point in the direction of the leap.
// The last flight pose is also the first pose on contact, including when catching a high ledge.
fn flight_head(chest: vec2f, pitch: f32, target_point: vec2f) -> vec4f {
    let offset = turned(vec2f(0.42, 0.17), pitch * 0.65);
    let sight = target_point - (chest + offset);
    let gaze = clamp(atan2(sight.y, max(sight.x, 0.3)), -1.0, 1.0) * 0.75;
    return vec4f(offset, gaze, 0.0);
}

fn leaping(m: Move, t: f32) -> State {
    var o: State;
    o.turn = select(PI, 0.0, m.d > 0.0);
    let pre = m.k.x;
    let push = m.k.y;
    let fly = m.k.z;
    let post = m.k.w;
    let way = (m.p.z - m.p.x) * m.d;
    let y0 = m.p.y;
    let y1 = m.p.w;
    let climb = m.kind == CLIMB;
    let drop = m.kind == DROP;
    let edge = m.edge.x;
    let s0 = m.s0;
    let s1 = m.s1;
    // Both sides of takeoff use the same last footholds.
    let hind = vec2f(home(0, s0), home(1, s0));
    let push_from = select(hind, max(hind, vec2f(edge - 0.37, edge - 0.27)), drop);
    let stand0 = standing(s0);
    let stand1 = standing(s1);
    let off0 = vec4f(0.0, y0, 0.0, y0);
    let off1 = vec4f(way, y1, way, y1);

    // The flight, from both its ends: the hind legs stretched behind, the forepaws on the ledge.
    let touch = vec2f(way + s1 - 0.08, y1);
    let hold = vec2f(way - s1 + 0.04, y1); // where a climbing cat gets hold of the ledge
    let grip = hold.x + min(0.14, 0.3 * s1); // its paws, a little way in from the rim
    var pitch1 = 0.0;
    var chest1 = touch + vec2f(-0.33, 0.62);
    if (climb) {
        pitch1 = 1.38;
        chest1 = hold + vec2f(-0.27, -0.62);
    }
    let guess = (chest1 - vec2f(0.45 + 0.25, y0 + 1.0)) / fly + vec2f(0.0, 0.5 * GRAVITY * fly);
    let fall = atan2(guess.y - GRAVITY * fly, max(abs(guess.x), 0.5));
    if (!climb) {
        pitch1 = clamp(fall * 0.52, -0.95, 0.05);
        chest1 = touch + mix(vec2f(-0.38, 0.55), vec2f(-0.16, 0.70), sat(-pitch1));
    }
    let com1 = chest1 - TRUNK * along(pitch1);
    let aim = normalize(guess);
    var pitch0 = clamp(atan2(aim.y, max(aim.x, 0.05)) * 0.86, -0.3, 1.25);
    let toes = vec2f(0.5 * (push_from.x + push_from.y), y0);
    var hips = toes + aim * 0.93;
    if (drop) {
        pitch0 = -0.80;
        hips = vec2f(edge + 0.02, y0 + 0.62);
    }
    let com0 = hips + TRUNK * along(pitch0);
    let v0 = (com1 - com0) / fly + vec2f(0.0, 0.5 * GRAVITY * fly);
    let v1 = v0 - vec2f(0.0, GRAVITY * fly);

    var ready = crouching(s0);
    // It gathers further for a high or a long leap.
    let far = sat((length(v0) - 5.0) / 6.0);
    ready.a += vec4f(-0.05, -0.02, -0.04, -0.06) * far;
    if (drop) {
        ready = standing(s0);
        ready.a = vec4f(edge + 0.10, 0.27, edge - 0.62, 0.76);
        ready.h = vec4f(0.27, -0.16, -0.95, 0.0);
        ready.t = vec4f(0.35, 0.35, 0.12, 0.0);
        ready.e = vec4f(0.07, 0.0, 0.2, 0.0);
    }

    mood.x = 0.35 + 0.65 * soft(t / 0.45) * (1.0 - soft((t - pre - push - fly - 0.1) / (post - 0.1)));
    mood.y = 0.2 * (1.0 - soft(t / 0.3)) + 0.2 * soft((t - pre - push - fly) / post);
    // Where it looks: at the ledge it wants to reach.
    let eye0 = vec2f(stand0.a.x + 0.4, y0 + 1.05);
    let to = vec2f(way, y1 + 0.1) - eye0;
    let gaze = clamp(atan2(to.y, max(to.x, 0.25)), -1.05, 1.05) * 0.85;

    let t_fly = t - pre - push;
    let t_land = t_fly - fly;
    var b: Body;
    var pos = vec4f(0.0);
    let tail_up = vec4f(0.58, 0.20, 0.05, 0.0);
    if (t_fly < 0.0) {
        // It judges the distance, crouches and pushes.
        let c = pre - t;
        let k = min(pre, select(0.5, 1.25, drop));
        let judging = pre - k;
        let down = softer(part(-k, -k * select(0.30, 0.60, drop), -c));
        let look_w = soft(t / min(0.3, pre * 0.5));
        b = mixed(stand0, ready, down);
        b.h.z = mix(b.h.z, gaze, look_w);
        b.h.y += 0.05 * look_w * sat(gaze) * (1.0 - down);
        for (var i = 0; i < 4; i++) {
            paw[i] = vec4f(home(i, s0), y0, 0.0, 1.0);
            toe[i] = vec4f(0.0);
        }
        if (judging > 0.25) {
            let sway = judge(&b, t, judging, gaze, m.stop, s0);
            o.turn += m.d * sway.x;
            // To a place below it stretches its neck forward and down over the edge.
            let reach = sat(-gaze / 0.45) * soft(t / 0.35) * (1.0 - 0.6 * sway.y) * (1.0 - down);
            b.h = vec4f(b.h.xy + vec2f(0.105, -0.285) * reach, b.h.zw);
            b.a.y -= 0.075 * reach;
        }
        if (drop) { b.h.z = mix(b.h.z, -0.95, soft((t - judging) / 0.3)); }
        if (!drop) {
            // The last dip.
            let dip = soft((0.15 - c) / 0.13);
            b.a += vec4f(-0.035, -0.03, -0.035, -0.035) * dip;
            b.e.y = 0.0;
        } else {
            // Feel over the rim, then shift the weight onto the hind paws one at a time.
            let approach = (t - judging) / k;
            let lean_out = soft(part(0.24, 0.84, approach));
            b.a += vec4f(0.12, -0.02, 0.14, -0.05) * lean_out;
            let doubt = sin(2.0 * PI * 1.3 * t) * soft((0.55 - c) / 0.2) * soft(c / 0.15);
            b.a += vec4f(0.012, 0.030, 0.0, 0.012) * doubt;
            for (var i = 0; i < 4; i++) {
                let u0 = home(i, s0);
                let begin = array<f32, 4>(0.22, 0.54, 0.02, 0.27)[i];
                let w = part(begin, begin + 0.28, approach);
                if (w <= 0.0) { continue; }
                if (fore(i)) {
                    let low = vec2f(edge + 0.14 + 0.04 * side(i), y0 - 0.46 - 0.05 * side(i));
                    let p = bend(vec2f(u0, y0), vec2f(edge + 0.16, y0 + 0.24), low, soft(w));
                    paw[i] = vec4f(p, 0.0, 0.0);
                    toe[i].y = 0.65 * soft(w);
                } else {
                    let lift = sin(PI * soft(w));
                    paw[i] = vec4f(mix(u0, push_from[i], softer(w)), y0 + 0.085 * lift, 0.0, select(0.0, 1.0, w >= 1.0));
                    toe[i].y = lift;
                }
            }
        }
        pos = b.a + off0;
        let p = t - pre;
        if (p > 0.0) {
            let chest0 = com0 + TRUNK * along(pitch0);
            let c0 = pos.xy;
            let h0 = pos.zw;
            pos = vec4f(path(c0, vec2f(0.0), chest0, v0, push, p), path(h0, vec2f(0.0), hips, v0, push, p));
            let w = soft(p / push);
            b.h = mix(b.h, vec4f(turned(vec2f(0.42, 0.17), pitch0 * 0.65), gaze, 0.0), w);
            b.t = mix(b.t, vec4f(0.1, -0.1, 0.05, 0.0), w);
            b.e = mix(b.e, vec4f(-0.05, 0.0, 0.5, 0.0), w);
            for (var i = 2; i < 4; i++) {
                let f = pos.xy + turned(vec2f(0.24 + 0.05 * side(i), -0.42), pitch0 * 0.7);
                let u = part(0.02 + 0.03 * f32(i - 2), 1.0, p / push);
                paw[i] = vec4f(mix(paw[i].xy, f, soft(u)), 0.0, select(0.0, paw[i].w, u <= 0.0));
                toe[i].y = mix(toe[i].y, 1.0, soft(u));
            }
        }
        // Up on the toes while pushing.
    } else if (t_land < 0.0) {
        let w = t_fly / fly;
        let com = com0 + v0 * t_fly - vec2f(0.0, 0.5 * GRAVITY * t_fly * t_fly);
        let pitch = mix(pitch0, pitch1, soft(w * 1.04));
        let tuck = sin(PI * w) * sin(PI * w);
        // Stretched, gathered, stretched.
        let half = TRUNK * along(pitch) * (1.0 - 0.10 * tuck);
        pos = vec4f(com + half, com - half);
        b = ready;
        b.e = vec4f(mix(-0.05, 0.02, soft(w)) + 0.15 * tuck, 0.0, mix(0.5, 0.2, w), 0.0);
        b.h = flight_head(pos.xy, pitch, vec2f(way + 0.2, y1));
        b.h.z = mix(gaze, b.h.z, soft(w * 1.5));
        b.t = mix(vec4f(0.1, -0.1, 0.05, 0.0), tail_up, soft(w));
        for (var i = 0; i < 4; i++) {
            let k = side(i);
            if (fore(i)) {
                let a = pos.xy + turned(vec2f(0.24 + 0.05 * k, -0.42), pitch0 * 0.7);
                let mid = pos.xy + turned(vec2f(0.36 + 0.05 * k, -0.30), pitch * 0.8);
                let reach = pos.xy + turned(vec2f(0.58 + 0.04 * k, -0.34), pitch * 0.9);
                var goal = vec2f(way + home(i, s1), y1);
                if (climb) { goal = vec2f(grip - 0.03 * k, y1); }
                var p = mix(a, mid, soft(w * 2.6));
                // The longer-reaching paw opens first. Both wrists level out at contact.
                let open = 0.34 + 0.045 * k;
                p = mix(p, reach, soft((w - open) / 0.35));
                let plant = part(0.56 + 0.035 * k, 1.0, w);
                // Reach from the moving shoulder. Keep just a wrist's worth of
                // extension in reserve to brake the paw as it meets the ledge.
                let left = chest1 - pos.xy;
                let extend = left * inverseSqrt(1.0 + dot(left, left) / (0.13 * 0.13));
                p = mix(p, pos.xy + (goal - chest1) + extend, softer(plant));
                paw[i] = vec4f(p, 0.0, 0.0);
                toe[i] = vec4f(0.0, mix(1.0, select(0.0, 0.2, climb), soft(plant)), 0.0, 0.0);
            } else {
                // Push back and down, even when the body is already falling.
                // Following its velocity then would kick the heels up into the tail.
                let push_way = normalize(vec2f(v0.x, max(v0.y, 0.65 * abs(v0.x) + 0.1)));
                let trail = pos.zw - push_way * 0.84 + vec2f(0.05 * k, 0.0);
                let tucked = pos.zw + turned(vec2f(0.02 + 0.06 * k, -0.40), pitch * 0.5);
                var under = pos.zw + turned(vec2f(0.12 + 0.05 * k, -0.52), pitch * 0.4);
                if (climb) { under = pos.zw + vec2f(0.06 * k, -0.60); }
                // Release in real time so a long flight cannot stretch the legs at takeoff.
                var p = mix(vec2f(push_from[i], y0), trail, soft(t_fly / min(0.075, 0.16 * fly)));
                p = mix(p, tucked, soft((w - 0.10) / 0.45));
                p = mix(p, under, soft((w - 0.58) / 0.42));
                paw[i] = vec4f(p, 0.0, 0.0);
                toe[i] = vec4f(0.0, soft(w / 0.25) * mix(1.0, select(0.4, 0.7, climb), soft((w - 0.6) / 0.4)), 0.0, 0.0);
            }
        }
    } else if (!climb) {
        // Forepaws, hind paws, and the whole body gives.
        let hard = sat(length(v1) / 9.0);
        let give = 0.15;
        let hips1 = com1 - TRUNK * along(pitch1);
        var deep = crouching(s1);
        deep = mixed(stand1, deep, 0.45 + 0.55 * hard);
        deep.a.x += 0.06;
        let low = deep.a + off1;
        let c = path(chest1, v1, low.xy, vec2f(0.0), give, t_land);
        let h = path(hips1, v1, low.zw, vec2f(0.0), give * 1.25, t_land);
        // Up again, a touch too far, and still.
        let up = t_land - give;
        let q = sat(up / (post - give));
        let rise = soft(q * 1.18) + 0.07 * sin(PI * sat((q - 0.55) / 0.45)) * (1.0 - q);
        let q_h = sat((up - 0.05) / (post - give - 0.05));
        let rise_h = soft(q_h * 1.1);
        let end = stand1.a + off1;
        pos = vec4f(mix(c, end.xy, rise), mix(h, end.zw, rise_h));
        b = mixed(deep, stand1, rise);
        b.h = mix(b.h, flight_head(chest1, pitch1, vec2f(way + 0.2, y1)), 1.0 - soft(t_land / 0.20));
        b.e.x = mix(0.02, b.e.x, soft(t_land / 0.12));
        b.e.y = 0.75 * soft(t_land / 0.05) * (1.0 - soft((t_land - 0.12) / 0.14));
        b.e.z = mix(0.2, b.e.z, soft(t_land / 0.2));
        b.t = mix(tail_up, stand1.t, softer(t_land / post));
        for (var i = 0; i < 4; i++) {
            let u1 = way + home(i, s1);
            if (fore(i)) {
                paw[i] = vec4f(u1, y1, 0.0, 1.0);
                toe[i] = vec4f(0.0);
            } else {
                let k = side(i);
                // Carry the flight velocity through first contact, then brake each paw on the ledge.
                let duration = 0.135 + 0.018 * k;
                let under = hips1 + turned(vec2f(0.12 + 0.05 * k, -0.52), pitch1 * 0.4);
                let foot = path(under, v1, vec2f(u1, y1), vec2f(0.0), duration, t_land);
                paw[i] = vec4f(foot, 0.0, select(0.0, 1.0, t_land >= duration));
                toe[i] = vec4f(0.0, 0.4 * (1.0 - soft(t_land / duration)), 0.0, 0.0);
            }
        }
    } else {
        // Hangs by the forepaws, treads air, pulls the chest over the edge and climbs on.
        let q = sat(t_land / post);
        let hips1 = com1 - TRUNK * along(pitch1);
        let swing = exp(-4.5 * q) * sin(2.0 * PI * 2.6 * q);
        let hang_c = chest1 + vec2f(0.0, -0.10) * soft(q / 0.10) + vec2f(0.02, -0.05) * swing;
        let hang_h = hips1 + vec2f(0.0, -0.08) * soft(q / 0.12) + vec2f(0.20, 0.03) * swing;
        let end = stand1.a + off1;
        let pull = soft((q - 0.18) / 0.50);
        let over = softer((q - 0.35) / 0.52);
        let on_top = vec2f(end.x - 0.10, y1 + 0.56);
        var c = bend(hang_c, hold + vec2f(-0.80, 0.26), on_top, pull);
        c = mix(c, end.xy, softer((q - 0.62) / 0.38));
        var h = bend(hang_h, hold + vec2f(-0.52, 0.52), end.zw, over);
        // Take weight on the leading foreleg before the hind legs lift the pelvis.
        let load_front = soft(part(0.55, 0.68, q)) * (1.0 - soft(part(0.68, 0.85, q)));
        c.y -= 0.085 * load_front;
        h.y -= 0.14 * soft(part(0.58, 0.73, q)) * (1.0 - soft(part(0.76, 0.96, q)));
        // The hips come along with the chest.
        let back = h - c;
        h = c + back * min(1.0, 1.02 / max(length(back), 0.01));
        pos = vec4f(c, h);
        b = stand1;
        let lean = atan2(c.y - h.y, max(c.x - h.x, 0.02));
        b.h = mix(vec4f(turned(vec2f(0.38, 0.12), min(lean, 1.0) * 0.55), 0.55, 0.0), stand1.h, softer((q - 0.45) / 0.5));
        b.h.z = mix(b.h.z, 0.10, soft((q - 0.2) / 0.3)) * (1.0 - soft((q - 0.8) / 0.2));
        // Keep the head on its flight path as the forelegs catch the body.
        b.h = mix(flight_head(chest1, pitch1, vec2f(way + 0.2, y1)), b.h, soft(q / 0.14));
        b.e = vec4f(mix(0.02, 0.12, soft(q * 4.0)) * (1.0 - soft((q - 0.7) / 0.3)) + stand1.e.x * soft((q - 0.7) / 0.3), 0.0, 0.45 * (1.0 - soft((q - 0.5) / 0.4)), 0.0);
        b.t = mix(tail_up, vec4f(0.25, 0.25, 0.35, 0.0), soft(q * 5.0));
        b.t = mix(b.t, stand1.t, softer((q - 0.55) / 0.45));
        let tread = soft(q / 0.08);
        for (var i = 0; i < 4; i++) {
            let k = side(i);
            let u1 = way + home(i, s1);
            if (fore(i)) {
                // The far paw reaches on first. The near one, in plain sight, holds until the chest is up.
                let begin = select(0.46, 0.63, k * m.d > 0.0);
                let w = part(begin, begin + 0.15, q);
                let from_p = grip - 0.03 * k;
                paw[i] = vec4f(mix(from_p, u1, softer(w)), y1 + 0.07 * sin(PI * soft(w)), 0.0, select(1.0, 0.0, w > 0.0 && w < 1.0));
                toe[i] = vec4f(0.0, 0.2 * (1.0 - soft(q / 0.1)), 0.0, 0.0);
            } else {
                let begin = select(0.73, 0.59, i == 1);
                let w = part(begin, begin + 0.21, q);
                let a = 2.0 * PI * 2.6 * q * post + select(0.0, PI, i == 1);
                var air = h + vec2f(0.06 * k, -0.60) + vec2f(0.17 * cos(a) + 0.05, 0.13 * sin(a) + 0.07) * tread;
                // Then it braces against the wall under the ledge and pushes. Once the leg is
                // stretched, the foot leaves the wall and trails.
                let rim = hold.x - 0.14;
                let wall = vec2f(rim - 0.08, y1 - 1.67 + 0.20 * k) - h;
                let brace = h + wall * min(1.0, (0.82 - 0.08 * k) / max(length(wall), 0.01));
                air = mix(air, brace, soft((q - 0.16 - 0.03 * k) / 0.12));
                // Fold the paw outside the rim, clear it, then set the pad down.
                let tuck = soft(part(0.0, 0.38, w));
                let across = softer(part(0.35, 0.93, w));
                let lift = soft(part(0.0, 0.61, w));
                let down = soft(part(0.67, 1.0, w));
                let x = mix(air.x, min(air.x, rim - 0.17), tuck);
                let y = mix(air.y, y1 + 0.12, lift);
                let p = vec2f(mix(x, u1, across), mix(y, y1, down));
                paw[i] = vec4f(p, 0.0, select(0.0, 1.0, w >= 1.0));
                toe[i] = vec4f(0.0, 0.7 * (1.0 - lift), 0.0, 0.0);
            }
        }
    }
    // Middle of the body along the way: from one place to the other.
    let mid = clamp((pos.x + pos.z) * 0.5, -0.4, way + 0.4);
    let w0 = 1.0 - soft(part(pre, pre + push, t));
    let w1 = soft(part(0.0, post, t_land));
    let ax = mix(mix(mid, 0.0, w0), way, w1);
    o.x = m.p.x + m.d * ax;
    o.y = mix(y0, y1, soft(part(0.0, fly, t_fly)));
    b.a = pos - vec4f(ax, o.y, ax, o.y);
    b.e.w = 0.0;
    o.b = b;
    for (var i = 0; i < 4; i++) {
        let p = paw[i];
        paw[i] = vec4f(m.p.x + m.d * p.x, p.y, ACROSS * side(i) * m.d, p.w);
    }
    return o;
}

fn load(row: i32, column: i32) -> vec4f { return textureLoad(in0, vec2i(column, row), 0); }

fn move_at(row: i32) -> Move {
    let a = load(row, 0);
    let c = load(row, 2);
    return Move(a.x, a.y, i32(a.z), a.w, load(row, 1), c.x, c.y, c.z, i32(c.w), load(row, 3), load(row, 6));
}

// The move going on at t.
fn row_at(t: f32, count: i32) -> i32 {
    var lo = 1;
    var hi = count;
    for (var k = 0; k < 11; k++) {
        if (lo < hi) {
            let mid = (lo + hi + 1) / 2;
            if (load(mid, 0).x <= t) { lo = mid; } else { hi = mid - 1; }
        }
    }
    return lo;
}

@compute @workgroup_size(16)
fn main(@builtin(global_invocation_id) id: vec3u) {
    let column = i32(id.x);
    if (column >= 48) {
        return;
    }
    let head = load(0, 0);
    let count = i32(head.x);
    if (count < 1) {
        return;
    }
    // Show time in sixteenths of a second and the part of one: exact however long the show runs.
    let drift = pn_drift(16.0);
    var cells = drift.cell;
    var rest_of = drift.part;
    var own = -1.0;
    if (params.beats >= 0.0) { own = params.beats * 960.0 / max(params.bpm, 1.0); }
    else if (params.clock >= 0.0) { own = params.clock * 16.0; }
    if (own >= 0.0) {
        cells = i32(floor(own));
        rest_of = own - floor(own);
    }
    let shift = f32(column - NOW) * STEP;
    let start = head.w;
    let round_cells = max(i32(round(head.y * 16.0)), 1);
    let repeats = load(0, 1).x > 0.5;
    var t = 0.0;
    lap = 0;
    if (repeats) {
        let first = i32(floor(start * 16.0));
        let at = cells - first;
        lap = at / round_cells;
        var inside = at - lap * round_cells;
        if (inside < 0) { inside += round_cells; lap -= 1; }
        t = f32(first) / 16.0 + (f32(inside) + rest_of) / 16.0;
        if (t < start) { t += head.y; lap -= 1; }
        // Where the cat leaves the picture and comes back, nothing is carried over from one side
        // to the other.
        let apart = load(row_at(t, count), 7);
        t += shift;
        if (apart.y > apart.x) {
            t = clamp(t, apart.x, apart.y - 0.001);
        } else {
            if (t < start) { t += head.y; lap -= 1; }
            if (t >= start + head.y) { t -= head.y; lap += 1; }
        }
    } else {
        let last = load(count, 0).x;
        let c0 = i32(floor(last * 16.0));
        if (cells <= c0 + 16) {
            t = max((f32(cells) + rest_of) / 16.0 + shift, 0.0);
        } else {
            // The last rest goes on for good: pieces of a minute where it stays in one posture, else of twelve seconds.
            let one = select(12, 60, whole(i32(load(count, 3).x))) * 16;
            var into = cells - c0;
            var piece = into / one;
            into -= piece * one;
            var s = (f32(into) + rest_of) / 16.0 + shift - (last - f32(c0) / 16.0);
            if (s < 0.0) { s += f32(one) / 16.0; piece -= 1; }
            if (s >= f32(one) / 16.0) { s -= f32(one) / 16.0; piece += 1; }
            lap = piece;
            t = last + s;
        }
    }

    let lo = row_at(t, count);
    var m = move_at(lo);
    let s = max(t - m.t0, 0.0);
    if (!repeats && lo == count) { m.len = select(12.0, 60.0, whole(i32(m.k.x))); }

    var o: State;
    if (m.kind == REST) { o = rest(m, s); }
    else if (m.kind == WALK) { o = walk(m, s); }
    else if (m.kind == TURN) { o = turning(m, s); }
    else if (m.kind == AWAY) {
        o.b = standing(m.s0);
        o.x = m.p.x;
        o.y = m.p.y;
        o.turn = select(PI, 0.0, m.d > 0.0);
        paws_home(o.x, o.y, m.s0, o.turn);
    }
    else { o = leaping(m, s); }

    let b = o.b;
    textureStore(out0, vec2i(column, 0), vec4f(o.x, o.turn, b.a.x, b.a.y + o.y));
    textureStore(out0, vec2i(column, 1), vec4f(b.a.z, b.a.w + o.y, b.e.x, 0.0));
    textureStore(out0, vec2i(column, 2), b.h);
    textureStore(out0, vec2i(column, 3), b.t);
    textureStore(out0, vec2i(column, 4), vec4f(b.e.y, b.e.z, o.y, b.e.w));
    if (column != NOW) {
        return;
    }
    for (var i = 0; i < 4; i++) {
        textureStore(out0, vec2i(i, 5), paw[i]);
        textureStore(out0, vec2i(i, 6), toe[i]);
        textureStore(out0, vec2i(4 + i, 5), face[i]);
    }
    textureStore(out0, vec2i(4, 6), lean);
    textureStore(out0, vec2i(5, 6), vec4f(fold, 0.0, 0.0));
    let four = (f32(cells & 63) + rest_of) / 16.0;
    // The stop it is at, or was at last while under way.
    var stop = i32(m.edge.y);
    var landed = 0.0;
    if (m.kind >= LEAP && m.kind <= DROP) {
        let since = s - m.k.x - m.k.y - m.k.z;
        if (since >= 0.0) { landed = 1.0 - sat(since / 0.35); }
        else { stop = i32(m.edge.z); }
    }
    stop = clamp(stop, 0, i32(head.z) - 1);
    textureStore(out0, vec2i(0, 7), vec4f(f32(stop + 1), load(stop + 1, 5).z, landed, f32(m.kind)));
    textureStore(out0, vec2i(1, 7), vec4f(select(1.0, 0.0, m.kind == AWAY), f32(lap), t, four));
    textureStore(out0, vec2i(2, 7), load(stop + 1, 4));
    textureStore(out0, vec2i(3, 7), mood);
}
