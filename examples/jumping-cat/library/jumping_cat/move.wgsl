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
//   row 6: heel or forearm down 0..1, toes down 0..1 while in the air, raised to the face 0..1, 0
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

struct Move { t0: f32, len: f32, kind: i32, d: f32, p: vec4f, s0: f32, s1: f32, hurry: f32, stop: i32, k: vec4f, edge: f32 }

// The paws, filled by the moves: x along the wall, y, z towards the audience, 1 while standing.
var<private> paw: array<vec4f, 4>;
var<private> toe: array<vec4f, 4>;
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
    let lean = soft(part(0.0, 0.8, t)) * (1.0 - soft(part(1.7, 2.5, t)));
    (*b).h += vec4f(-0.05, 0.03, 0.42 + 0.03 * sin(t * 17.0) * open, 0.10) * lean;
    (*b).a.y += 0.02 * lean;
    (*b).e.y = max((*b).e.y, soft(part(0.35, 0.9, t)) * (1.0 - soft(part(1.8, 2.3, t))));
    (*b).e.z = max((*b).e.z, 0.65 * open);
    mood.z = open;
}

// ---- Moves

fn rest(m: Move, time: f32) -> State {
    var o: State;
    o.x = m.p.x;
    o.y = m.p.y;
    o.turn = select(PI, 0.0, m.d > 0.0);
    let s = m.s0;
    let stand = standing(s);
    var act = i32(m.k.x);
    // A long stay is a row of shorter ones, each with an idea of its own. Sleep is left whole.
    var len = m.len;
    var t = time;
    var piece = 0;
    if (act != 4 && len > 18.0) {
        let n = max(round(len / 12.0), 1.0);
        let one = len / n;
        piece = i32(min(floor(t / one), n - 1.0));
        t -= f32(piece) * one;
        len = one;
    }
    let who = m.stop + 131 * piece;
    let r = rnd(who, lap, 1u);
    if (act == 0) {
        if (len < 2.6) { act = select(2, 6, r < 0.45); }
        else if (len < 5.0) { act = select(select(select(2, 5, r > 0.80 && len > 3.4), 6, r < 0.55), 1, r < 0.32); }
        else if (len < 9.0) {
            act = 3;
            if (r > 0.30) { act = 8; }
            if (r > 0.52) { act = 1; }
            if (r > 0.66) { act = 9; }
            if (r > 0.88) { act = 5; }
        } else {
            act = 4;
            if (r > 0.34) { act = 10; }
            if (r > 0.52) { act = 3; }
            if (r > 0.74) { act = 8; }
            if (r > 0.88) { act = 9; }
        }
        // Lying stretched out takes room.
        if (act == 10 && s < 0.45) { act = 4; }
    }

    // How deep in the posture: 0 stands, 1 sits or lies.
    var into = 0.95;
    var out = 0.8;
    if (act == 4) { into = 1.7; out = 1.2; }
    let squeeze = min(1.0, len * 0.72 / (into + out));
    into *= squeeze;
    out *= squeeze;
    let w_in = part(0.0, into, t);
    let w_out = part(len - out, len, t);
    let low = softer(w_in) * (1.0 - softer(w_out));

    let around = look(t, 1.55, who, 11u);
    let ends = soft(t / 0.35) * soft((len - t) / 0.35);
    var b = stand;
    b.h += vec4f(0.0, 0.02, around.y, around.x) * vec4f(1.0, 1.0, ends, ends);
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
                    let back = t > whole * 0.5;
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
        var down = sitting(s);
        let flat_out = act == 4 || act == 10;
        if (flat_out) { down = lying(s); }
        let hold = t - into;
        let still = len - into - out;
        if (act == 4) {
            let nod = soft(part(0.6, 2.2, hold)) * (1.0 - soft(part(still - 0.9, still - 0.1, hold)));
            var awake = down;
            awake.h += vec4f(0.0, 0.0, around.y * 0.4, around.x) * soft(hold / 0.5) * soft((still - hold) / 0.4);
            down = mixed(awake, asleep(s), nod);
            // Breath.
            let breath = sin(hold * 2.0 * PI * 0.33);
            down.e.x += 0.022 * breath;
            down.a.y += 0.008 * breath;
        } else if (act == 10) {
            // Over on its side, legs out; the head stays up, and the tip of the tail beats.
            let live = soft(hold / 0.5) * soft((still - hold) / 0.5);
            let roll = soft(part(-0.35, 0.75, hold)) * (1.0 - soft(part(still - 0.8, still + 0.25, hold)));
            let gaze = look(t, 2.6, who, 21u);
            down.a = mix(down.a, vec4f(0.31, 0.235, -0.37, 0.20), roll);
            down.h = mix(down.h, vec4f(0.27, 0.30, -0.06, 0.45), roll);
            down.h += vec4f(0.0, 0.0, 0.5 * gaze.y, 0.5 * max(gaze.x, 0.0)) * live;
            down.e.x = mix(down.e.x, 0.02 + 0.012 * sin(hold * 2.0), roll);
            down.t.y += (0.40 * glance(t, 1.5, who, 23u).x) * live;
            down.e.y = 0.45 * soft(part(1.0, 2.5, hold)) * live;
            mood.w = roll;
            mood.y = mix(mood.y, 1.0, roll);
            // Once it stretches all it has.
            let far = soft(part(2.0, 2.8, hold)) * (1.0 - soft(part(3.6, 4.4, hold))) * live;
            down.h.z += 0.25 * far;
            down.e.x -= 0.05 * far;
            down.e.y = max(down.e.y, far);
            toe[0].z = roll;
            toe[1].z = far;
            toe[2].z = sin(hold * 1.7) * live;
        } else {
            let live = soft(hold / 0.4) * soft((still - hold) / 0.4);
            let gaze = look(t, 1.9, who, 21u);
            down.h += vec4f(0.0, 0.0, gaze.y, gaze.x) * live;
            down.t.y += (0.35 * glance(t, 1.3, who, 23u).x - 0.10) * live;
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
                down.h = mix(down.h, vec4f(0.20 + 0.03 * blow, 0.36, 0.16 + 0.10 * sin(hold * 2.4), 0.18), w);
                down.a += vec4f(0.05 * blow, 0.03 * up, 0.0, 0.0);
                down.e.y = 0.0;
                down.t.y += 0.5 * sin(hold * 5.0) * w;
                mood = mix(mood, vec4f(1.0, 0.0, 0.0, 0.0), w);
                toe[0].z = up;
                toe[1].z = blow;
                toe[2].z = 0.5 * sin(i * 2.4);
            }
            if (act == 3) {
                let w = soft(part(0.15, 0.65, hold)) * (1.0 - soft(part(still - 0.6, still - 0.1, hold)));
                let mid = still * 0.55;
                // Licks the paw, then wipes the face with it.
                let wipe = soft(part(mid - 0.2, mid + 0.2, hold));
                let lick = sin(hold * 2.0 * PI * 2.4) * (1.0 - wipe);
                let rub = sin((hold - mid) * 2.0 * PI * 1.15) * wipe;
                down.h = mix(down.h, vec4f(0.205, 0.245 + 0.018 * lick, -0.50 + 0.12 * lick - 0.18 * wipe + 0.10 * rub, 0.22 + 0.10 * rub), w);
                down.e.y = mix(down.e.y, 0.62, w);
                down.e.z = mix(down.e.z, 0.35 + 0.25 * wipe, w);
                toe[0].z = w;
                toe[1].z = lick;
                toe[2].z = rub;
                toe[3].z = wipe;
            }
        }
        b = mixed(stand, down, low);
        // A small dip before it gets up.
        // The paws: the hind ones come forward, the fore ones back; and out again.
        let lift = vec4f(toe[0].z, toe[1].z, toe[2].z, toe[3].z);
        let g = gathered(s);
        for (var i = 0; i < 4; i++) {
            let u0 = home(i, s);
            var u1 = select(-0.09 + 0.03 * side(i), 0.215 - 0.035 * side(i), fore(i));
            if (flat_out) { u1 = select(-0.10 + 0.03 * side(i), 0.50 - 0.25 * g - 0.04 * side(i), fore(i)); }
            if (!flat_out && g > 0.5) { u1 = select(-0.03, 0.17, fore(i)); }
            let order = array<f32, 4>(0.30, 0.48, 0.02, 0.18);
            let a0 = order[i];
            let go = part(a0, a0 + 0.36, w_in) - part(0.62 - a0, 0.98 - a0, w_out);
            step_paw(i, o.x, o.y, u0, u1, go, 0.06, o.turn);
            if (!fore(i)) { toe[i].x = low; }
            // The forearms of a lying cat rest on the ledge.
            if (fore(i) && flat_out) { toe[i].x = low; }
            if (act == 10 && lift.x > 0.0) {
                let near = side(i) * m.d > 0.0;
                var to = vec3f(select(-0.80, 0.80, fore(i)), 0.03, 0.30);
                if (near) { to += vec3f(select(0.17, -0.15, fore(i)), 0.045 + 0.02 * lift.z, 0.10); }
                to.x += select(-0.14, 0.12, fore(i)) * lift.y;
                let goal = vec3f(o.x + to.x * m.d, o.y + to.y + 0.05 * sin(PI * lift.x), to.z);
                paw[i] = vec4f(mix(paw[i].xyz, goal, lift.x), 0.0);
                toe[i] = mix(toe[i], vec4f(0.0, 0.8, 0.0, 0.0), lift.x);
            }
        }
        if (act == 9 && lift.x > 0.0) {
            let i = select(2, 3, m.d > 0.0);
            let from_p = vec2f(0.215 - 0.035 * side(i), 0.0);
            let cocked = vec2f(0.36, 0.60 + 0.06 * lift.z);
            let at = mix(bend(from_p, vec2f(0.42, 0.25), cocked, lift.x), vec2f(0.74, 0.84 + 0.10 * lift.z), lift.y);
            put_paw(i, o.x, o.y + at.y, at.x, ACROSS * side(i), o.turn, 0.0);
            toe[i] = vec4f(0.0, lift.x * (1.0 - lift.y), 0.0, 0.0);
        }
        if (act == 3 && lift.x > 0.0) {
            // The paw on the audience's side.
            let i = select(2, 3, m.d > 0.0);
            let mouth = vec2f(b.a.x + b.h.x + 0.185, b.a.y + b.h.y - 0.265);
            let ear = vec2f(b.a.x + b.h.x + 0.17 - 0.05 * lift.z, b.a.y + b.h.y + 0.07 + 0.13 * lift.z);
            let to = mix(mouth + vec2f(0.02, -0.035 * lift.y), ear, lift.w);
            let from_p = vec2f(0.215 - 0.035 * side(i), 0.0);
            let at = bend(from_p, vec2f(0.45, 0.35), to, lift.x);
            put_paw(i, o.x, o.y + at.y, at.x, ACROSS * side(i) * mix(1.0, 0.7, lift.x), o.turn, 0.0);
            toe[i] = vec4f(0.0, lift.x, lift.x, 0.0);
        }
    } else {
        paws_home(o.x, o.y, s, o.turn);
    }
    b.e.y = max(b.e.y, blink(t) * (1.0 - b.e.y));
    // An ear flicks.
    let flick = t / 2.3;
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
    var g = Gait(1.32, 0.34, vec4f(0.0, 0.50, 0.25, 0.75), 0.75, 0.10, 0.014);
    if (speed > 5.6) { g = Gait(4.3, 0.62, vec4f(0.0, 0.09, 0.42, 0.53), 0.53, 0.26, 0.05); }
    else if (speed > 2.5) { g = Gait(2.3, 0.50, vec4f(0.0, 0.50, 0.50, 0.0), 0.50, 0.17, 0.03); }
    let run = soft((speed - 4.5) / 2.0);
    let n = max(round(far / g.reach), 1.0);
    let whole = n - 1.0 + g.last + g.swing;
    // Gathers speed and slows down again.
    let r = clamp(0.30 / max(m.len, 0.01), 0.06, 0.5);
    let q = sat(t / m.len);
    let v = min(min(q, 1.0 - q) / r, 1.0);
    var w = (q - 0.5 * r) / (1.0 - r);
    if (q < r) { w = q * q / (2.0 * r * (1.0 - r)); }
    if (q > 1.0 - r) { w = 1.0 - (1.0 - q) * (1.0 - q) / (2.0 * r * (1.0 - r)); }
    let phase = w * whole;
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
            var u = m.p.x + at + m.d * mix(h0, h1, at / select(way, 1.0, far < 1e-4));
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
        let py = mix(ground.x, ground.y, soft(p * 1.6 - select(0.6, 0.0, rise > 0.0)))
            + (g.high * mix(0.6, 1.0, v) + 0.35 * abs(ground.y - ground.x)) * sin(PI * pow(p, 0.85));
        paw[i] = vec4f(px, py, ACROSS * side(i) * m.d, select(1.0, 0.0, up));
        toe[i] = vec4f(0.0, select(0.0, sin(PI * min(p * 1.3, 1.0)), up), 0.0, 0.0);
    }

    var b = standing(s);
    let on_way = soft(phase / 0.5) * soft((whole - phase) / 0.5);
    let c1 = 2.0 * PI * phase;
    let trot = soft((speed - 2.3) / 0.8);
    // Shoulders and hips rise over the leg that carries them.
    let two = cos(2.0 * c1 - 1.9);
    let two_h = cos(2.0 * c1 - 0.4);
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
    b.t = mix(b.t, mix(up_tail, run_tail, soft((speed - 2.4) / 3.0)), on_way);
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
    // Two steps each: fore paws first.
    for (var i = 0; i < 4; i++) {
        let order = array<f32, 4>(0.20, 0.10, 0.12, 0.0);
        let a0 = order[i];
        let w1 = part(a0, a0 + 0.27, q);
        let w2 = part(0.50 + a0 * 1.1, 0.77 + a0 * 1.1, q);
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

// Places here run from the take-off point in the direction of the leap.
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
    let edge = m.edge;
    let s0 = m.s0;
    let s1 = m.s1;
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
    let toes = vec2f(home(0, s0) * 0.5 + home(1, s0) * 0.5, y0);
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
    let early = 0.055;
    if (t_fly < 0.0) {
        // Look, crouch, wiggle, push.
        let c = pre - t;
        let k = min(pre, 1.25);
        let down = softer(part(-k, -k * 0.60, -c));
        let look_w = soft(t / min(0.3, pre * 0.5));
        b = mixed(stand0, ready, down);
        b.h.z = mix(b.h.z, gaze, look_w);
        b.h.y += 0.05 * look_w * sat(gaze) * (1.0 - down);
        if (drop) { b.h.z = mix(gaze, -0.95, soft(t / 0.3)); }
        let calm = soft((pre - 0.85) / 0.35);
        let sway = calm * soft((0.74 - c) / 0.14) * soft((c - 0.13) / 0.10);
        if (!drop) {
            // The rump: up, and from side to side.
            let q = 2.0 * PI * 3.9 * (0.74 - c);
            b.a += vec4f(0.0, -0.015, 0.012 * sin(q), 0.085 + 0.030 * sin(2.0 * q)) * sway;
            o.turn += 0.17 * sin(q) * sway * m.d;
            b.t.x += 0.30 * sin(q + 1.0) * sway;
            b.t.y += 0.35 * sway;
            for (var i = 0; i < 4; i++) {
                paw[i] = vec4f(home(i, s0), y0, 0.0, 1.0);
                toe[i] = vec4f(0.0);
                if (!fore(i)) {
                    let up = max(0.0, sin(q) * side(i)) * sway;
                    paw[i].y += 0.045 * up;
                    paw[i].w = select(1.0, 0.0, up > 0.001);
                }
            }
            // The last dip.
            let dip = soft((0.15 - c) / 0.13);
            b.a += vec4f(-0.035, -0.03, -0.035, -0.035) * dip;
            b.e.y = 0.0;
        } else {
            // Feels its way down with one paw, then the other, and hesitates.
            let doubt = sin(2.0 * PI * 1.3 * t) * soft((0.55 - c) / 0.2) * soft(c / 0.15);
            b.a += vec4f(0.012, 0.030, 0.0, 0.012) * doubt;
            for (var i = 0; i < 4; i++) {
                let u0 = home(i, s0);
                let begin = -k * select(0.62 - 0.17 * f32(i), 0.98 - 0.17 * f32(i - 2), fore(i));
                let w = part(begin, begin + k * 0.30, -c);
                let up = w > 0.0 && w < 1.0;
                if (fore(i)) {
                    let low = vec2f(edge + 0.06, y0 - 0.50 - 0.05 * side(i));
                    let p = bend(vec2f(u0, y0), vec2f(edge + 0.16, y0 + 0.24), low, soft(w));
                    paw[i] = vec4f(p, 0.0, select(1.0, 0.0, up));
                } else {
                    let u1 = edge - 0.17 + 0.03 * side(i);
                    paw[i] = vec4f(mix(u0, u1, softer(w)), y0 + 0.07 * sin(PI * soft(w)), 0.0, select(1.0, 0.0, up));
                }
                toe[i] = vec4f(0.0, select(0.0, sin(PI * w), up), 0.0, 0.0);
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
            b.h = mix(b.h, vec4f(turned(vec2f(0.40, 0.16), pitch0 * 0.65), gaze, 0.0), w);
            b.t = mix(b.t, vec4f(0.1, -0.1, 0.05, 0.0), w);
            b.e = mix(b.e, vec4f(-0.05, 0.0, 0.5, 0.0), w);
            for (var i = 2; i < 4; i++) {
                let f = pos.xy + turned(vec2f(0.24 + 0.05 * side(i), -0.42), pitch0 * 0.7);
                let u = part(0.02 + 0.03 * f32(i - 2), 1.0, p / push);
                paw[i] = vec4f(mix(paw[i].xy, f, soft(u)), 0.0, select(0.0, 1.0, u <= 0.0));
                toe[i] = vec4f(0.0, soft(u), 0.0, 0.0);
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
        b.h = vec4f(turned(vec2f(0.42, 0.17), pitch * 0.65), 0.0, 0.0);
        let sight = vec2f(way + 0.2, y1) - (pos.xy + b.h.xy);
        let there = clamp(atan2(sight.y, max(sight.x, 0.3)), -1.0, 1.0);
        b.h.z = mix(gaze, there * 0.75, soft(w * 1.5));
        b.t = mix(vec4f(0.1, -0.1, 0.05, 0.0), vec4f(0.75, 0.30, 0.05, 0.0), soft(w));
        for (var i = 0; i < 4; i++) {
            let k = side(i);
            if (fore(i)) {
                let a = pos.xy + turned(vec2f(0.24 + 0.05 * k, -0.42), pitch0 * 0.7);
                let mid = pos.xy + turned(vec2f(0.36 + 0.05 * k, -0.30), pitch * 0.8);
                let reach = pos.xy + turned(vec2f(0.58 + 0.04 * k, -0.34), pitch * 0.9);
                var goal = vec2f(way + home(i, s1), y1);
                if (climb) { goal = vec2f(grip - 0.03 * k, y1); }
                var p = mix(a, mid, soft(w * 2.6));
                p = mix(p, reach, soft((w - 0.35) / 0.35));
                p = mix(p, goal, softer((w - 0.55) / 0.45));
                paw[i] = vec4f(p, 0.0, 0.0);
                toe[i] = vec4f(0.0, 1.0 - 0.8 * soft((w - 0.6) / 0.4), 0.0, 0.0);
            } else {
                let from_u = select(home(i, s0), edge - 0.17 + 0.03 * k, drop);
                // Leaves the ledge late and trails, then swings through under the body.
                let trail = pos.zw - normalize(mix(v0, v0 - vec2f(0.0, GRAVITY * t_fly), 0.6)) * 0.84 + vec2f(0.05 * k, 0.0);
                let tucked = pos.zw + turned(vec2f(0.02 + 0.06 * k, -0.40), pitch * 0.5);
                var under = pos.zw + turned(vec2f(0.12 + 0.05 * k, -0.52), pitch * 0.4);
                if (climb) { under = pos.zw + vec2f(0.06 * k, -0.60); }
                var p = mix(vec2f(from_u, y0), trail, soft(w / 0.16));
                p = mix(p, tucked, soft((w - 0.10) / 0.45));
                p = mix(p, under, soft((w - 0.58) / 0.42));
                paw[i] = vec4f(p, 0.0, 0.0);
                toe[i] = vec4f(0.0, soft(w / 0.25) * (1.0 - 0.6 * soft((w - 0.6) / 0.4)), 0.0, 0.0);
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
        let head1 = vec4f(turned(vec2f(0.42, 0.17), pitch1 * 0.65), 0.0, 0.0);
        let sight = vec2f(way + 0.2, y1) - (chest1 + head1.xy);
        let there = clamp(atan2(sight.y, max(sight.x, 0.3)), -1.0, 1.0) * 0.75;
        b.h = mix(b.h, vec4f(head1.xy, there, 0.0), 1.0 - soft(t_land / 0.20));
        b.e.x = mix(0.02, b.e.x, soft(t_land / 0.12));
        b.e.y = 0.75 * soft(t_land / 0.05) * (1.0 - soft((t_land - 0.12) / 0.14));
        b.e.z = mix(0.2, b.e.z, soft(t_land / 0.2));
        b.t = mix(vec4f(0.75, 0.30, 0.05, 0.0), stand1.t, softer(t_land / post));
        for (var i = 0; i < 4; i++) {
            let u1 = way + home(i, s1);
            if (fore(i)) {
                paw[i] = vec4f(u1, y1, 0.0, 1.0);
                toe[i] = vec4f(0.0);
            } else {
                let k = side(i);
                let w = part(0.0, 0.125 + 0.02 * k, t_land);
                let under = pos.zw + turned(vec2f(0.12 + 0.05 * k, -0.52), pitch1 * 0.4);
                let over = max(0.0, sin(PI * w)) * 0.10;
                paw[i] = vec4f(mix(under, vec2f(u1, y1), soft(w)) + vec2f(0.0, over), 0.0, select(0.0, 1.0, w >= 1.0));
                toe[i] = vec4f(0.0, 0.4 * (1.0 - w), 0.0, 0.0);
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
        let over = softer((q - 0.34) / 0.50);
        let on_top = vec2f(end.x - 0.10, y1 + 0.56);
        var c = bend(hang_c, hold + vec2f(-0.80, 0.26), on_top, pull);
        c = mix(c, end.xy, softer((q - 0.62) / 0.38));
        var h = bend(hang_h, hold + vec2f(-0.52, 0.52), end.zw, over);
        // The hips come along with the chest.
        let back = h - c;
        h = c + back * min(1.0, 1.02 / max(length(back), 0.01));
        pos = vec4f(c, h);
        b = stand1;
        let lean = atan2(c.y - h.y, max(c.x - h.x, 0.02));
        b.h = mix(vec4f(turned(vec2f(0.38, 0.12), min(lean, 1.0) * 0.55), 0.55, 0.0), stand1.h, softer((q - 0.45) / 0.5));
        b.h.z = mix(b.h.z, 0.10, soft((q - 0.2) / 0.3)) * (1.0 - soft((q - 0.8) / 0.2));
        b.e = vec4f(mix(0.02, 0.12, soft(q * 4.0)) * (1.0 - soft((q - 0.7) / 0.3)) + stand1.e.x * soft((q - 0.7) / 0.3), 0.0, 0.45 * (1.0 - soft((q - 0.5) / 0.4)), 0.0);
        b.t = mix(vec4f(0.75, 0.30, 0.05, 0.0), vec4f(0.25, 0.25, 0.35, 0.0), soft(q * 5.0));
        b.t = mix(b.t, stand1.t, softer((q - 0.55) / 0.45));
        let tread = soft(q / 0.08);
        for (var i = 0; i < 4; i++) {
            let k = side(i);
            let u1 = way + home(i, s1);
            if (fore(i)) {
                // The far paw reaches on first. The near one, in plain sight, holds until the chest is up.
                let begin = select(0.47, 0.60, k * m.d > 0.0);
                let w = part(begin, begin + 0.15, q);
                let from_p = grip - 0.03 * k;
                paw[i] = vec4f(mix(from_p, u1, softer(w)), y1 + 0.07 * sin(PI * soft(w)), 0.0, select(1.0, 0.0, w > 0.0 && w < 1.0));
                toe[i] = vec4f(0.0, 0.2 * (1.0 - soft(q / 0.1)), 0.0, 0.0);
            } else {
                let begin = select(0.74, 0.64, i == 1);
                let w = part(begin, begin + 0.17, q);
                let a = 2.0 * PI * 2.6 * q * post + select(0.0, PI, i == 1);
                var air = h + vec2f(0.06 * k, -0.60) + vec2f(0.17 * cos(a) + 0.05, 0.13 * sin(a) + 0.07) * tread;
                // Then it braces against the wall under the ledge and pushes. Once the leg is
                // stretched, the foot leaves the wall and trails.
                let wall = vec2f(hold.x - 0.05, y1 - 1.72 + 0.13 * k) - h;
                let brace = h + wall * min(1.0, 0.84 / max(length(wall), 0.01));
                air = mix(air, brace, soft((q - 0.16 - 0.03 * k) / 0.12));
                let p = bend(air, vec2f(min(air.x, u1 - 0.10), y1 + 0.16), vec2f(u1, y1), soft(w));
                paw[i] = vec4f(p, 0.0, select(0.0, 1.0, w >= 1.0));
                toe[i] = vec4f(0.0, 0.7 * (1.0 - w), 0.0, 0.0);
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
    return Move(a.x, a.y, i32(a.z), a.w, load(row, 1), c.x, c.y, c.z, i32(c.w), load(row, 3), load(row, 6).x);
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
        t = f32(first) / 16.0 + (f32(inside) + rest_of) / 16.0 + shift;
        if (t < start) { t += head.y; lap -= 1; }
        if (t >= start + head.y) { t -= head.y; lap += 1; }
        // The rounds are apart where the cat leaves the picture: nothing is carried over from one
        // side to the other.
        if (load(count, 0).z == f32(AWAY)) {
            let now = t - shift;
            if (now >= start + head.y) { t = start; lap += 1; }
            if (now < start) { t = start + head.y - 0.001; lap -= 1; }
        }
    } else {
        let last = load(count, 0).x;
        let c0 = i32(floor(last * 16.0));
        if (cells <= c0 + 16) {
            t = max((f32(cells) + rest_of) / 16.0 + shift, 0.0);
        } else {
            // The last rest goes on for good: pieces of a minute asleep, else of twelve seconds.
            let one = select(12, 60, load(count, 3).x == 4.0) * 16;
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

    // The move going on at t.
    var lo = 1;
    var hi = count;
    for (var k = 0; k < 11; k++) {
        if (lo < hi) {
            let mid = (lo + hi + 1) / 2;
            if (load(mid, 0).x <= t) { lo = mid; } else { hi = mid - 1; }
        }
    }
    var m = move_at(lo);
    let s = max(t - m.t0, 0.0);
    if (!repeats && lo == count) { m.len = select(12.0, 60.0, m.k.x == 4.0); }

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
    }
    let four = (f32(cells & 63) + rest_of) / 16.0;
    // The stop it is at, or was at last while under way.
    var stop = m.stop;
    var landed = 0.0;
    if (m.kind >= LEAP && m.kind <= DROP) {
        let since = s - m.k.x - m.k.y - m.k.z;
        if (since >= 0.0) { landed = 1.0 - sat(since / 0.35); }
        else { stop = max(stop - 1, 0); }
    }
    stop = clamp(stop, 0, i32(head.z) - 1);
    textureStore(out0, vec2i(0, 7), vec4f(f32(stop + 1), load(stop + 1, 5).z, landed, f32(m.kind)));
    textureStore(out0, vec2i(1, 7), vec4f(select(1.0, 0.0, m.kind == AWAY), f32(lap), t, four));
    textureStore(out0, vec2i(2, 7), load(stop + 1, 4));
    textureStore(out0, vec2i(3, 7), mood);
}
