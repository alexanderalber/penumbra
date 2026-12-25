// The cat's timetable: from the stops to a list of moves (turn, walk, leap, climb, rest), each with
// its start time. One invocation goes through the stops in order. It cooks when a stop or a param
// changes, not every frame.
//
// Without times the plan goes on until its rows are full: many rounds, or one long walk with
// `wander`, each visit with a seed of its own. Then it starts again. With times it is one round.
//
// Lengths are in cat heights: x to the right, y up, the picture's lower left corner is 0, 0.
//
// in0, in1: the wired table (place, cue of stops.wgsl); in2, in3: the typed one. The typed one gives
// the stops while the wired one has no rows. Otherwise it gives the times and actions that the
// wired one lacks, row by row, so frames can come from a drawing and their times from typing.
//
// Out, 8 texels wide. Row 0: moves, seconds of a round, stops, the time the round starts at;
// then 1 while rounds repeat, stops that come late, the largest delay. Row r from 1, a move:
//   0: start, length, kind, heading (1 right, -1 left)
//   1: x, y at its start, x, y at its end: the middle between fore and hind paws, on the ledge
//   2: half the distance of fore to hind paws at start and end, hurry 0..1, number of the visit
//   3: by kind; leap, climb, drop: seconds before the push, of the push, of the flight, after it
//      walk: 1 while the ground changes, the edge left, the edge reached, 0
//      rest: action, room before and behind the middle, 0
//   6: a drop: from its start to the ledge's end; the stop it is at or on the way to, the one before
//   7: start and end of the way from entering the picture to leaving it; 0, 0 where it never leaves
//   4: a stop's ledge (row r is stop r): left, right, height, 1
//   5: time wanted (-1: none given), time of the first arrival, seconds late, action
//
// @dispatch 1
// @param picture_w float = 1920 1..16384 -- width of the picture in pixels
// @param picture_h float = 1080 1..16384 -- height of the picture in pixels
// @param size float = 0.13 0.02..0.6 -- height of the cat's shoulders as a share of the picture's height
// @param seed int = 1 0..1000 -- another number gives other pauses, places and ideas
// @param rest float = 5 0.5..30 -- seconds: how long the cat stays at a stop without a time; washing, lying down and sleeping take longer
// @param hesitate float = 7 0.5..15 -- seconds: the longest time the cat judges the distance before a leap; mostly it takes a third of that or less
// @param after choice(leave|back|stay) = leave -- after the last stop; leave: it jumps out of the picture and the round starts again; back: it returns to the first stop; stay: it stays at the last stop for good
// @param away float = 3 0..60 -- seconds: how long the picture stays empty between two rounds, with after leave
// @param round float = 0 0..600 -- length of a round in seconds, or in beats with in_beats; 0: as long as the stops need, and without times no two rounds are alike; a shorter length than they need is ignored
// @param in_beats bool = false -- round counts beats
// @param order choice(table|across|wander) = table -- the order of the stops; table: as in the table; across: from left to right; wander: on and on to a near place it has not been to lately
// @param ledge choice(top|sill) = top -- where the cat walks on a drawn window; top: on its upper edge; sill: inside it on the lower edge, which takes the column h
// @param bpm float = 120 20..300 -- beats per minute, for the column beat and for in_beats

const REST: f32 = 0.0;
const WALK: f32 = 1.0;
const TURN: f32 = 2.0;
const LEAP: f32 = 3.0;
const CLIMB: f32 = 4.0;
const DROP: f32 = 5.0;
const AWAY: f32 = 6.0;

const MOST: i32 = 64;
const ROWS: i32 = 640;
const GRAVITY: f32 = 17.0;
const PUSH: f32 = 0.19;
const LEAST_DOUBT: f32 = 0.5;

fn aspect() -> f32 { return max(params.picture_w, 1.0) / max(params.picture_h, 1.0); }

struct Ledge { l: f32, r: f32, y: f32, at: f32, act: i32 }
struct Route { kind: f32, from_x: f32, to_x: f32, d: f32, flight: f32, half: f32, effort: f32 }

var<private> moves: i32 = 0;
var<private> now: f32 = 0.0;
var<private> x: f32 = 0.0;
var<private> dir: f32 = 1.0;
var<private> on: Ledge;
var<private> visit: array<i32, 64>;
// The visit that was the last one at each place, -1: none.
var<private> seen: array<i32, 64>;
var<private> place: i32 = 0;
var<private> before_it: i32 = 0;

fn finite(v: f32) -> bool {
    return (bitcast<u32>(v) & 0x7f800000u) != 0x7f800000u;
}

fn rnd(i: i32, k: u32) -> f32 {
    return f32(pn_hash(vec3u(u32(i), k, u32(params.seed) + 77u)).x >> 8u) / 16777216.0;
}

fn put(row: i32, column: i32, v: vec4f) {
    textureStore(out0, vec2i(column, row), v);
}

fn cell(k: i32, part: i32, wired: bool) -> vec4f {
    if (wired) {
        let p = vec2i(k, 0);
        if (part == 0) { return textureLoad(in0, p, 0); }
        var c = textureLoad(in1, p, 0);
        if (k < i32(textureDimensions(in3).x)) {
            let own = textureLoad(in3, p, 0);
            if (own.w > 0.5) {
                if (!(c.x > 0.0) && !(c.y > 0.0)) { c = vec4f(own.xy, c.zw); }
                if (!(c.z > 0.0)) { c.z = own.z; }
            }
        }
        return c;
    }
    if (part == 0) { return textureLoad(in2, vec2i(k, 0), 0); }
    return textureLoad(in3, vec2i(k, 0), 0);
}

fn width_of(wired: bool) -> i32 {
    return select(i32(textureDimensions(in3).x), i32(textureDimensions(in1).x), wired);
}

// Row k of the table can be stood on.
fn usable(k: i32, wired: bool) -> bool {
    let a = cell(k, 0, wired);
    let c = cell(k, 1, wired);
    if (c.w < 0.5 || !finite(a.x) || !finite(a.y) || !finite(a.z) || !finite(a.w)) {
        return false;
    }
    return abs(a.x) <= 4.0 && abs(a.y) <= 4.0 && abs(a.z) <= 8.0 && abs(a.w) <= 8.0;
}

fn ledge(k: i32, wired: bool) -> Ledge {
    let a = cell(k, 0, wired);
    let c = cell(k, 1, wired);
    let s = aspect() / params.size;
    var e: Ledge;
    e.l = min(a.x, a.x + a.z) * s;
    e.r = max(a.x, a.x + a.z) * s;
    // No width: a spot with room for the paws. A narrow one: the paws come together.
    let half = select(max((e.r - e.l) * 0.5, 0.2), 0.62, abs(a.z) < 1e-6);
    let mid = (e.l + e.r) * 0.5;
    e.l = min(e.l, mid - half);
    e.r = max(e.r, mid + half);
    let y = select(min(a.y, a.y + a.w), max(a.y, a.y + a.w), params.ledge == ledge_sill);
    e.y = (1.0 - y) / params.size;
    e.at = 0.0;
    if (finite(c.y) && c.y > 0.0) { e.at = c.y * 60.0 / max(params.bpm, 1.0); }
    if (finite(c.x) && c.x > 0.0) { e.at = c.x; }
    e.act = select(0, i32(clamp(round(c.z), 0.0, 11.0)), finite(c.z));
    return e;
}

fn stance(e: Ledge) -> f32 {
    return clamp((e.r - e.l) * 0.5 - 0.1, 0.12, 0.5);
}

// The place nearest to `want` where all four paws are on the ledge.
fn stand(e: Ledge, want: f32) -> f32 {
    let room = stance(e) + 0.1;
    if (e.r - e.l <= room * 2.0) {
        return (e.l + e.r) * 0.5;
    }
    return clamp(want, e.l + room, e.r - room);
}

fn emit(kind: f32, length: f32, to: vec2f, half: f32, hurry: f32, stop: i32, extra: vec4f) {
    if (moves >= ROWS - 2) {
        return;
    }
    moves += 1;
    put(moves, 0, vec4f(now, length, kind, dir));
    put(moves, 1, vec4f(x, on.y, to));
    put(moves, 2, vec4f(stance(on), half, hurry, f32(stop)));
    put(moves, 3, extra);
    put(moves, 6, vec4f(0.0, f32(place), f32(before_it), 0.0));
    put(moves, 7, vec4f(0.0));
    now += length;
    x = to.x;
}

// Seconds to walk `way`, at ease or as fast as it can. A long way is trotted.
fn walk_time(way: f32, hurry: f32) -> f32 {
    if (way < 0.01) {
        return 0.0;
    }
    let ease = way / mix(1.75, 4.6, smoothstep(4.0, 11.0, way)) + 0.35;
    let rush = way / 9.5 + 0.22;
    return mix(ease, rush, hurry);
}

fn turn_time(hurry: f32) -> f32 {
    return mix(1.0, 0.44, hurry);
}

// Seconds of the way from `a`, looking `d`, to `b`. `then` is the heading wanted there.
fn way_time(a: f32, d: f32, b: f32, then: f32, hurry: f32) -> f32 {
    var t = 0.0;
    var face = d;
    if (abs(b - a) > 0.01) {
        let to = sign(b - a);
        if (to != face) { t += turn_time(hurry); }
        face = to;
        t += walk_time(abs(b - a), hurry);
    }
    if (then != 0.0 && then != face) { t += turn_time(hurry); }
    return t;
}

fn turn(to: f32, hurry: f32, stop: i32) {
    if (to != dir) {
        emit(TURN, turn_time(hurry), vec2f(x, on.y), stance(on), hurry, stop, vec4f(0.0));
        dir = to;
    }
}

// Stays where it is. The room before and behind the paws says which actions fit.
fn rest(length: f32, act: f32, stop: i32) {
    let ends = select(vec2f(x - on.l, on.r - x), vec2f(on.r - x, x - on.l), dir > 0.0);
    emit(REST, length, vec2f(x, on.y), stance(on), 0.0, stop, vec4f(act, ends, 0.0));
}

fn go(b: f32, then: f32, hurry: f32, stop: i32) {
    if (abs(b - x) > 0.01) {
        turn(sign(b - x), hurry, stop);
        emit(WALK, walk_time(abs(b - x), hurry), vec2f(b, on.y), stance(on), hurry, stop, vec4f(0.0));
    }
    if (then != 0.0) { turn(then, hurry, stop); }
}

// Seconds it judges the distance before it crouches: 1 to 3 as a rule, now and then very long,
// longer where the leap is hard.
fn doubt(r: Route, stop: i32) -> f32 {
    let u = rnd(stop, 5u);
    let v = rnd(stop, 13u);
    var share = 0.04 + 0.34 * u;
    if (v < 0.10) { share = 0.05 * u; }
    if (v > 0.90 - 0.17 * r.effort) { share = 0.40 + 0.60 * u; }
    share = min(share * mix(0.85, 1.30, r.effort), 1.0);
    return mix(LEAST_DOUBT, max(params.hesitate, LEAST_DOUBT), share);
}

// Seconds before the push: it judges the distance, then crouches or feels its way down.
fn before(kind: f32, hurry: f32, judge: f32) -> f32 {
    return mix(judge + select(0.5, 1.25, kind == DROP), 0.3, hurry);
}

fn settle(kind: f32, hurry: f32) -> f32 {
    if (kind == CLIMB) { return mix(1.9, 1.05, hurry); }
    return mix(0.62, 0.42, hurry);
}

// How the cat gets from `at` on ledge `a` to ledge `b`.
fn route(a: Ledge, at: f32, looks: f32, b: Ledge) -> Route {
    var r: Route;
    let half = stance(b);
    r.half = half;
    let rise = b.y - a.y;
    let mid = (b.l + b.r) * 0.5;
    r.d = select(-1.0, 1.0, mid > at);
    // Above or below each other: it goes on the way it looks, when there is room.
    if (abs(mid - at) < 0.4) { r.d = looks; }
    let gap = max(max(b.l - a.r, a.l - b.r), 0.0);
    r.effort = clamp(max(rise / 3.0, (gap - 1.2) / 5.0), 0.0, 1.0);
    if (gap < 0.45 && abs(rise) < 0.3) {
        r.kind = WALK;
        r.from_x = at;
        r.to_x = stand(b, mid + (rnd(i32(b.y * 64.0), 9u) - 0.5) * 0.3 * (b.r - b.l));
        r.d = select(-1.0, 1.0, r.to_x > at);
        r.flight = 0.0;
        return r;
    }
    r.kind = LEAP;
    var reach = 1.7 + 0.12 * abs(rise);
    if (rise > 2.3) {
        r.kind = CLIMB;
        reach = 1.35;
    } else if (rise < -1.9) {
        r.kind = DROP;
        reach = 1.9;
    }
    let near = select(b.r, b.l, r.d > 0.0);
    r.to_x = stand(b, near);
    r.from_x = stand(a, r.to_x - r.d * reach);
    if ((r.to_x - r.from_x) * r.d < reach) {
        r.to_x = stand(b, r.from_x + r.d * reach);
    }
    if (abs(r.from_x - at) < 0.15) { r.from_x = at; }
    // Reaching down needs the ledge's end under the forepaws.
    let edge = select(a.l, a.r, r.d > 0.0);
    if (r.kind == DROP && ((edge - r.from_x) * r.d > stance(a) + 0.35 || (r.to_x - edge) * r.d < 0.3)) {
        r.kind = LEAP;
    }
    let way = abs(r.to_x - r.from_x);
    // Heights of the middle of the body where the flight starts and ends.
    var y0 = a.y + 1.0;
    var y1 = b.y + 0.72;
    var over = min(0.28 + 0.085 * way, 2.6);
    if (r.kind == CLIMB) {
        y1 = b.y - 1.0;
        over = 0.1;
    }
    if (r.kind == DROP) {
        y0 = a.y + 0.45;
        over = 0.06;
    }
    let top = max(y0, y1) + over;
    r.flight = sqrt(2.0 * (top - y0) / GRAVITY) + sqrt(2.0 * (top - y1) / GRAVITY);
    r.flight = max(r.flight, way / 17.0);
    return r;
}

// The seconds the leap itself takes until the forepaws touch.
fn air(r: Route) -> f32 {
    return select(PUSH + r.flight, 0.0, r.kind == WALK);
}

// Goes to the next ledge and onto it. Returns the time of arrival.
fn travel(r: Route, b: Ledge, hurry: f32, stop: i32, judge: f32) -> f32 {
    if (r.kind == WALK) {
        turn(r.d, hurry, stop);
        let edges = select(vec2f(on.l, b.r), vec2f(on.r, b.l), r.d > 0.0);
        let way = abs(r.to_x - x);
        if (way > 0.01) {
            emit(WALK, walk_time(way, hurry), vec2f(r.to_x, b.y), r.half, hurry, stop,
                vec4f(1.0, edges, 0.0));
        }
        on = b;
        return now;
    }
    go(r.from_x, r.d, hurry, stop);
    let pre = before(r.kind, hurry, judge);
    let post = settle(r.kind, hurry);
    let touch = now + pre + PUSH + r.flight;
    let a_from = vec2f(x, on.y);
    emit(r.kind, pre + PUSH + r.flight + post, vec2f(r.to_x, b.y), r.half, hurry, stop,
        vec4f(pre, PUSH, r.flight, post));
    let edge = select(a_from.x - on.l, on.r - a_from.x, r.d > 0.0);
    put(moves, 6, vec4f(edge, f32(place), f32(before_it), 0.0));
    on = b;
    return touch;
}

fn travel_time(r: Route, a: f32, d: f32, hurry: f32, judge: f32) -> f32 {
    if (r.kind == WALK) {
        return way_time(a, d, r.to_x, 0.0, hurry);
    }
    return way_time(a, d, r.from_x, r.d, hurry) + before(r.kind, hurry, judge) + air(r);
}

// Seconds an action needs at least, getting down and up included. move.wgsl has the same numbers.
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
        default: { return 1.2; }
    }
}

// Seconds an action takes at ease, when the table gives no times.
fn rest_time(act: i32, stop: i32) -> f32 {
    let t = params.rest * (0.65 + 0.8 * rnd(stop, 3u));
    let r = rnd(stop, 14u);
    switch act {
        case 0: {
            // Now and then long enough to lie down or to wash.
            return select(t, max(t, 9.5 + 7.0 * r), params.rest >= 3.0 && rnd(stop, 15u) < 0.45);
        }
        case 2, 7: { return t; }
        case 3: { return max(t, 9.5 + 7.0 * r); }
        case 9: { return max(t, 8.7 + 2.5 * r); }
        case 11: { return max(t, 7.5 + 3.5 * r); }
        // Three to ten seconds down there.
        case 4, 10: { return max(t, least(act) + 7.0 * r); }
        default: { return max(t, least(act) + 1.5 * r); }
    }
}

// Everything between two arrivals. `want` is the time of the next one, 0: when it suits the cat.
fn leg(b: Ledge, to: i32, stop: i32, want: f32) -> vec2f {
    let act = on.act;
    // A place to rest between where it is and where it leaves from.
    let direct = route(on, x, dir, b);
    let w = on.r - on.l;
    let mid = (on.l + on.r) * 0.5 + (rnd(stop, 4u) - 0.5) * 0.35 * w;
    let spot = stand(on, mid);
    let calm = way_time(x, dir, spot, 0.0, 0.0);
    var face = dir;
    if (abs(spot - x) > 0.01) { face = sign(spot - x); }
    var r = route(on, spot, face, b);
    var judge = doubt(r, stop);
    let have = want - now;
    var hurry = 0.0;
    if (want <= 0.0) {
        go(spot, 0.0, 0.0, stop);
        rest(rest_time(act, stop), f32(act), stop);
    } else {
        // The time wanted counts. What the stay does not need goes into judging the distance.
        let stay = have - calm - travel_time(r, spot, face, 0.0, LEAST_DOUBT);
        if (stay >= 0.8) {
            let more = min(judge - LEAST_DOUBT, 0.6 * max(stay - max(least(act), 2.0), 0.0));
            judge = LEAST_DOUBT + more;
            go(spot, 0.0, 0.0, stop);
            rest(stay - more, f32(act), stop);
        } else {
            r = direct;
            judge = LEAST_DOUBT;
            let ease = travel_time(r, x, dir, 0.0, judge);
            let rush = travel_time(r, x, dir, 1.0, judge);
            if (have > ease + 0.05) {
                rest(have - ease, f32(act), stop);
            } else {
                hurry = clamp((ease - have) / max(ease - rush, 0.01), 0.0, 1.0);
            }
        }
    }
    before_it = place;
    place = to;
    let came = travel(r, b, hurry, stop + 1, judge);
    return vec2f(came, select(0.0, max(came - want, 0.0), want > 0.0));
}

// A ledge outside the picture, on the side nearer to `e`.
fn outside(e: Ledge) -> Ledge {
    var o = e;
    let w = aspect() / params.size;
    let left = (e.l + e.r) * 0.5 < w * 0.5;
    // A ledge that reaches the side is walked on from there.
    if ((left && e.l <= 0.0) || (!left && e.r >= w)) {
        o.y = e.y;
    } else {
        o.y = clamp(e.y - 0.4, 0.0, 1.0 / params.size);
    }
    o.l = select(w + 1.7, -4.2, left);
    o.r = select(w + 4.2, -1.7, left);
    o.at = 0.0;
    o.act = 0;
    return o;
}

// Where a wandering cat goes next: to a near place it has not been to for a while. `home`: a place
// it should come near to, -1: none.
fn wander(n: i32, stop: i32, here: i32, home: i32, avoid: i32, wired: bool) -> i32 {
    let mid = (on.l + on.r) * 0.5;
    var end = 0.0;
    if (home >= 0) {
        let e = ledge(visit[home], wired);
        end = (e.l + e.r) * 0.5;
    }
    var best = here;
    var low = 1e30;
    for (var k = 0; k < n; k++) {
        if (k == here && n > 1) { continue; }
        let e = ledge(visit[k], wired);
        let to = (e.l + e.r) * 0.5;
        let was = seen[k];
        let age = select(stop - was, stop + n, was < 0);
        var cost = (length(vec2f(to - mid, 1.5 * (e.y - on.y))) + 1.0) * (0.4 + rnd(k * 67 + stop, 6u));
        cost /= pow(1.0 + f32(age) / f32(n), 1.5);
        if (home >= 0) { cost += abs(to - end) + select(0.0, 1e4, k == home); }
        if (was >= 0 && age <= avoid) { cost += 1e5 * f32(avoid + 1 - age); }
        if (cost < low) {
            low = cost;
            best = k;
        }
    }
    return best;
}

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (id.x > 0u) {
        return;
    }
    var wired = false;
    for (var k = 0; k < min(width_of(true), MOST); k++) {
        wired = wired || usable(k, true);
    }
    var n = 0;
    for (var k = 0; k < min(width_of(wired), MOST); k++) {
        if (usable(k, wired)) {
            visit[n] = k;
            n += 1;
        }
    }
    if (n == 0) {
        put(0, 0, vec4f(0.0));
        return;
    }
    if (params.order == order_across) {
        for (var i = 0; i < n; i++) {
            var best = i;
            var low = 1e9;
            for (var k = i; k < n; k++) {
                let e = ledge(visit[k], wired);
                let cost = (e.l + e.r) * 0.5;
                if (cost < low) {
                    low = cost;
                    best = k;
                }
            }
            let t = visit[i];
            visit[i] = visit[best];
            visit[best] = t;
        }
    }
    let timed = params.order == order_table;
    let roams = params.order == order_wander;
    var times = false;
    for (var i = 0; i < n; i++) {
        let e = ledge(visit[i], wired);
        seen[i] = -1;
        times = times || (timed && e.at > 0.0);
        put(i + 1, 4, vec4f(e.l, e.r, e.y, 1.0));
        put(i + 1, 5, vec4f(select(-1.0, e.at, timed && e.at > 0.0), -1.0, 0.0, f32(e.act)));
    }
    let round_s = params.round * select(1.0, 60.0 / max(params.bpm, 1.0), params.in_beats != 0u);
    // Nothing fixes the length: then the plan holds as many visits as fit.
    let long = !times && round_s <= 0.0 && (n > 1 || params.after == after_leave) && params.after != after_stay;

    let first = ledge(visit[0], wired);
    var late_count = 0.0;
    var late_most = 0.0;
    var start = 0.0;
    var repeats = 1.0;
    var stop = 0;
    // From the first stop to the last one, and with `leave` once more from the outside.
    for (var tour = 0; tour < 200; tour++) {
        var count = n;
        if (long && roams && n > 1) { count = n + i32(rnd(tour, 16u) * f32(n + 1)); }
        if (long && roams && params.after == after_leave) { count = min(count, max(n, 24)); }
        if (tour > 0 && (!long || moves + 7 * count + 24 > ROWS)) { break; }
        let from_move = moves + 1;
        let from_time = now;
        var came = vec2f(0.0);
        if (params.after != after_back) {
            before_it = place;
            if (tour > 0 && roams) { place = wander(n, stop, place, -1, 1, wired); }
            else { place = 0; }
            let e = ledge(visit[place], wired);
            on = outside(e);
            if (tour == 0) { before_it = place; }
            let left = on.r < 0.0;
            dir = select(-1.0, 1.0, left);
            x = stand(on, select(on.l, on.r, left));
            let want = select(0.0, e.at, times);
            let r = route(on, x, dir, e);
            let ease = travel_time(r, x, dir, 0.6, LEAST_DOUBT);
            // Nobody sees the start: it may be short, and shorter still when the first stop is soon.
            let quick = select(0.6, 1.0, want > 0.0 && want < ease);
            if (want > ease) {
                emit(AWAY, want - ease, vec2f(x, on.y), stance(on), 0.0, stop, vec4f(0.0));
            }
            let t = travel(r, e, quick, stop, LEAST_DOUBT);
            came = vec2f(t, select(0.0, max(t - want, 0.0), want > 0.0));
        } else if (tour == 0) {
            start = select(0.0, first.at, times);
            now = start;
            on = first;
            x = stand(on, (on.l + on.r) * 0.5);
            came = vec2f(start, 0.0);
        } else {
            // Round after round it goes on from the last stop to the first.
            let to = select(0, wander(n, stop, place, -1, clamp(n / 2, 1, 6), wired), roams);
            came = leg(ledge(visit[to], wired), to, stop, 0.0);
            stop += 1;
        }
        for (var i = 0; i < count; i++) {
            if (came.y > 0.02) {
                late_count += 1.0;
                late_most = max(late_most, came.y);
            }
            if (seen[place] < 0) {
                let e = ledge(visit[place], wired);
                put(place + 1, 5, vec4f(select(-1.0, e.at, times && e.at > 0.0), came, f32(e.act)));
            }
            seen[place] = stop;
            if (i + 1 < count) {
                var next = i + 1;
                if (roams) {
                    // Without a way back it goes to every place once.
                    next = wander(n, stop, place, -1, select(n, clamp(n / 2, 1, 6), long), wired);
                }
                let to = ledge(visit[next], wired);
                came = leg(to, next, stop, select(0.0, max(to.at, 0.001 * f32(to.at > 0.0)), times));
                stop += 1;
            }
        }
        if (params.after != after_leave) { continue; }
        var want = 0.0;
        if (round_s > 0.0) { want = max(round_s - 0.7, now + 0.02); }
        _ = leg(outside(on), place, stop, want);
        stop += 1;
        var end = now + params.away;
        if (round_s > 0.0) { end = max(now, round_s); }
        end = max(ceil(end * 16.0) / 16.0, 1.0);
        emit(AWAY, end - now, vec2f(x, on.y), stance(on), 0.0, stop, vec4f(0.0));
        now = end;
        for (var r = from_move; r <= moves; r++) { put(r, 7, vec4f(from_time, now, 0.0, 0.0)); }
    }

    // The end, where the way does not lead out of the picture.
    if (params.after == after_stay) {
        repeats = 0.0;
        let w = on.r - on.l;
        go(stand(on, (on.l + on.r) * 0.5 + (rnd(n, 4u) - 0.5) * 0.3 * w), 0.0, 0.0, stop);
        rest(1e6, f32(on.act), stop);
    } else if (params.after == after_back && n == 1) {
        // Whole sixteenths of a second, so that round after round is counted exactly.
        rest(ceil(max(max(round_s, 8.0 * params.rest), 1.0) * 16.0) / 16.0, f32(on.act), stop);
    } else if (params.after == after_back) {
        if (roams && place == 0) {
            let to = wander(n, stop, place, 0, 1, wired);
            _ = leg(ledge(visit[to], wired), to, stop, 0.0);
            stop += 1;
        }
        // The way back must end on the first stop's middle, looking right as at the start.
        let home = stand(first, (first.l + first.r) * 0.5);
        let r = route(on, x, dir, first);
        let tail = settle(r.kind, 0.0) + way_time(r.to_x, r.d, home, 1.0, 0.0) + 0.3;
        var want = 0.0;
        if (round_s > 0.0) { want = max(start + round_s - tail, now + 0.02); }
        _ = leg(first, 0, stop, want);
        go(home, 1.0, 0.0, stop + 1);
        var end = ceil((now - start) * 16.0) / 16.0;
        if (round_s > 0.0) { end = max(end, ceil(round_s * 16.0) / 16.0); }
        let left = start + end - now;
        if (left > 0.001) {
            rest(left, 7.0, stop + 1);
        }
        now = start + end;
    }
    put(0, 0, vec4f(f32(moves), now - start, f32(n), start));
    put(0, 1, vec4f(repeats, late_count, late_most, 0.0));
}
