// The skeleton: from the body and paws of move.wgsl to the shapes cat.wgsl draws. Everything is
// placed in space (x along the wall, y up, z towards the audience), in cat heights.
//
// in0: move.wgsl's picture
// Out, 40 texels wide:
//   rows 0 to 2, a column per part: one end and its radius; the other end and its radius;
//      the point that bends it, how near its side is to the audience 0..1
//      0..15 legs, four each (upper, lower, foot, toes): left hind, right hind, left fore, right fore
//      16..20 tail, curves; 28 trunk, a curve from the hips to the chest; 31, 32 neck; 33 belly
//   row 3: 0 skull, its scale; 1 nose way, ears back; 2 crown way, eyes open; 3 left ear way, mouth open
//          4 pupils 0 slit..1 round, content 0..1, 0, a paw before the face 0..1; 5 fur, ruff, tail, trousers;
//          6 legs, build, ears, ear tufts
//          8 the trunk's back; 9 its side; 10 ahead
//   row 4: 0 box round the cat: left, bottom, right, top; 1 shown, stop, seconds late, landing
//          2 x, y of the middle, heading, speed; 3 kind of move, ledge, round, seconds into it
//          4 the box in depth: from, to
//
// @dispatch 1
// @param breed choice(long_haired|slim) = long_haired -- the build; long_haired: heavy, with a ruff, trousers, tufted ears and a bushy tail; slim: long legs, short coat, thin tail
// @param build float = 1 0.8..1.4 -- how heavy the body is; 1: as the breed
// @param legs float = 1 0.6..1.5 -- thickness of legs and paws
// @param head float = 1 0.7..1.4 -- size of the head
// @param ears float = 1 0.6..1.6 -- length of the ears
// @param ear_tufts float = 1 0..2 -- length of the tufts on the ears, long_haired only
// @param fur float = 1 0..1.5 -- length of the coat, long_haired only
// @param ruff float = 1 0..1.5 -- fullness of the ruff and the cheeks, long_haired only
// @param trousers float = 1 0..1.5 -- fur behind the thighs, long_haired only
// @param tail float = 1 0.4..1.6 -- length of the tail
// @param tail_fur float = 1 0..1.6 -- thickness of the tail

const NOW: i32 = 36;
const PI: f32 = 3.14159265;

struct Breed { build: f32, legs: f32, head: f32, ears: f32, ear_tufts: f32, fur: f32, ruff: f32, trousers: f32, tail_fur: f32 }

var<private> cat: Breed;

fn breed() -> Breed {
    var c = Breed(1.32, 1.50, 1.13, 0.90, 0.80, 1.0, 1.0, 1.0, 1.0);
    if (params.breed == breed_slim) { c = Breed(1.03, 1.12, 1.0, 1.10, 0.0, 0.0, 0.0, 0.0, 0.12); }
    return Breed(c.build * params.build, c.legs * params.legs, c.head * params.head, c.ears * params.ears,
        c.ear_tufts * params.ear_tufts, c.fur * params.fur, c.ruff * params.ruff, c.trousers * params.trousers, c.tail_fur * params.tail_fur);
}

fn take(row: i32, column: i32) -> vec4f {
    return textureLoad(in0, vec2i(clamp(column, 0, 47), row), 0);
}

// The mean round a moment: `wide` in steps of 20 ms.
fn calm(row: i32, middle: f32, wide: f32) -> vec4f {
    var sum = vec4f(0.0);
    var all = 0.0;
    let at = f32(NOW) + middle;
    // Centre even the widest head filter within the 24 samples.
    let first = i32(floor(at)) - min(11, i32(ceil(2.5 * wide)));
    for (var k = 0; k < 24; k++) {
        let c = first + k;
        let d = (f32(c) - at) / wide;
        if (abs(d) < 2.5) {
            let w = exp(-d * d) * smoothstep(2.5, 2.0, abs(d));
            sum += w * take(row, c);
            all += w;
        }
    }
    return sum / max(all, 1e-6);
}

fn put(row: i32, column: i32, v: vec4f) { textureStore(out0, vec2i(column, row), v); }

var<private> low: vec3f = vec3f(1e6);
var<private> high: vec3f = vec3f(-1e6);

fn grow(p: vec3f, r: f32) {
    low = min(low, p - r);
    high = max(high, p + r);
}

fn limb(column: i32, a: vec3f, b: vec3f, ra: f32, rb: f32, near: f32) {
    put(0, column, vec4f(a, ra));
    put(1, column, vec4f(b, rb));
    put(2, column, vec4f((a + b) * 0.5, near));
    grow(a, ra);
    grow(b, rb);
}

// The joint between two bones from a to b. It lies on one side of the line between them, `front`
// of it for a knee and behind it for an elbow, whichever way the leg points, so it never flips.
// Bones too short for the way are stretched a little: the ends stay where they are.
fn joint(a: vec3f, b: vec3f, l1: f32, l2: f32, front: vec3f) -> vec3f {
    let way = b - a;
    let d = max(length(way), 1e-4);
    let n = way / d;
    let most = (l1 + l2) * 0.995;
    let k = max(d / most, 1.0);
    let x = clamp((l1 * l1 - l2 * l2) * k * k / (2.0 * d) + 0.5 * d, 0.0, d);
    let h = sqrt(max(l1 * l1 * k * k - x * x, 0.0));
    // Folded up tight, the line has no direction to speak of: then it stays in front.
    let side = (front * (-n.y) + vec3f(0.0, 1.0, 0.0) * dot(n, front)) * d + front * 0.09;
    return a + n * x + side / max(length(side), 1e-3) * h;
}

fn sat(v: f32) -> f32 { return clamp(v, 0.0, 1.0); }
fn soft(v: f32) -> f32 { let x = sat(v); return x * x * (3.0 - 2.0 * x); }

// The tail's radius along its length: slender, or a brush that is widest past its middle.
fn thick(along: f32) -> f32 {
    let bush = 0.105 * cat.tail_fur * smoothstep(-0.05, 0.45, along) * (1.0 - 0.88 * smoothstep(0.62, 1.05, along));
    return mix(0.050, 0.034, along) + 0.030 * exp(-along * 9.0) + bush;
}

// Where a knot lies along the tail; the first and the last curve reach its ends.
fn tail_part(knot: f32) -> f32 {
    if (knot < 1.0) { return 0.0; }
    if (knot > 5.0) { return 1.0; }
    return knot / 6.0;
}

@compute @workgroup_size(1)
fn main(@builtin(global_invocation_id) id: vec3u) {
    let state = take(7, 0);
    let time = take(7, 1);
    if (id.x > 0u || time.x < 0.5) {
        return;
    }
    cat = breed();
    let up = vec3f(0.0, 1.0, 0.0);
    let r0 = calm(0, 0.0, 1.9);
    let r1 = calm(1, 0.0, 1.9);
    let r4 = calm(4, 0.0, 1.0);
    let ahead = vec3f(cos(r0.y), 0.0, sin(r0.y));
    let mood = take(7, 3);
    let level = vec3f(-sin(r0.y), 0.0, cos(r0.y));
    // Over on its side it shows the audience its belly.
    let lean = take(6, 4);
    let roll_h = 1.12 * mood.w;
    let roll_c = 1.12 * lean.x;
    let roll = 0.5 * (roll_h + roll_c);
    let to_us = sign(level.z + 1e-4);
    let across = level * cos(roll) + up * sin(roll) * to_us;
    let across_h = level * cos(roll_h) + up * sin(roll_h) * to_us;
    let across_c = level * cos(roll_c) + up * sin(roll_c) * to_us;
    let o = vec3f(r0.x, 0.0, 0.0);
    let ledge = take(4, NOW).z;

    // ---- Trunk
    var chest = o + ahead * r0.z + up * r0.w;
    var hips = o + ahead * r1.x + up * r1.y;
    // Sitting or lying, a heavier cat with a longer coat comes to rest higher.
    let rests = calm(3, 0.0, 2.0).w;
    let bulk = 0.150 * cat.build + 0.045 * cat.fur + 0.045;
    hips.y += rests * max(ledge + bulk - hips.y, 0.0);
    chest.y += rests * max(ledge + bulk + 0.02 - chest.y, 0.0);
    let trunk = chest - hips;
    let long = max(length(trunk), 0.2);
    let axis = trunk / long;
    // Keep the same side of the spine even as a climbing cat passes vertical.
    var back = normalize(up * dot(axis, ahead) - ahead * axis.y);
    let away_z = vec3f(0.0, 0.0, 1.0);
    // Hips and chest go over one after the other.
    var back_h = back * cos(roll_h) - away_z * sin(roll_h);
    back_h -= axis * dot(back_h, axis);
    var back_c = back * cos(roll_c) - away_z * sin(roll_c);
    back_c -= axis * dot(back_c, axis);
    back = 0.5 * (back_h + back_c);
    // Pitched past upright its back is behind it.
    let middle = (chest + hips) * 0.5 + back * (r1.z * 1.0 + 0.015);
    let full = clamp(sqrt(0.94 / long), 0.86, 1.22);
    let front = chest + ahead * 0.02 - up * 0.01;
    // One curve from the hips over the middle to the chest.
    let hub = 2.0 * middle - 0.5 * (hips + front);
    put(0, 28, vec4f(hips, full));
    put(1, 28, vec4f(front, 0.0));
    put(2, 28, vec4f(hub, 1.0));
    let deep = 0.24 * cat.build + 0.08 * cat.fur;
    grow(hips, deep);
    grow(front, deep);
    grow(middle, deep);
    let taut = 0.175 * sat(r1.z / 0.12) * full + 0.02;
    limb(33, mix(hips, front, 0.22), mix(hips, front, 0.85), taut, taut, 1.0);
    put(3, 7, take(6, 5));
    put(3, 8, vec4f(back, 0.0));
    put(3, 9, vec4f(across, 0.0));
    put(3, 11, vec4f(0.5 * (back_c - back_h), 0.0));
    put(3, 10, vec4f(ahead, 0.0));

    // ---- Head: it looks where the cat will be a moment later
    let h_at = calm(2, 1.0, 2.2);
    let h_look = calm(2, 4.0, 2.4);
    let turn = calm(0, 6.0, 2.6).y;
    let heading = turn + h_look.w * (0.5 * PI - turn);
    let pitch = h_look.z;
    let flat_f = vec3f(cos(heading), 0.0, sin(heading));
    let f = flat_f * cos(pitch) + up * sin(pitch);
    let u0 = up * cos(pitch) - flat_f * sin(pitch);
    let s0 = vec3f(-sin(heading), 0.0, cos(heading));
    // Tilted to one side.
    let u = u0 * cos(lean.y) + s0 * sin(lean.y);
    let s = s0 * cos(lean.y) - u0 * sin(lean.y);
    let hs = cat.head * 1.17;
    let neck_way = normalize(ahead + 0.35 * flat_f);
    // The head stays level while the body bobs under it.
    let steady = mix(r0.w, calm(0, 0.0, 6.0).w, 0.45 * sat(1.0 - abs(calm(0, 3.0, 2.0).w - calm(0, -3.0, 2.0).w) * 4.0));
    let skull = vec3f(chest.x, steady, chest.z) + neck_way * (h_at.x - 0.035 * cat.ruff) + up * (h_at.y + 0.10 * (hs - 1.0) - 0.055 * cat.ruff) + level * lean.z;
    let nape = mix(chest, skull, 0.5) + up * 0.015;
    let wool = 0.075 * cat.ruff;
    limb(31, chest + up * 0.02, nape, 0.165 + 0.6 * wool, 0.125 + wool, 1.0);
    limb(32, nape, skull - (f * 0.05 + u * 0.05) * hs, 0.125 + wool, 0.120 * hs + 0.6 * wool, 1.0);
    let laid = clamp(calm(4, 2.0, 1.6).y, 0.0, 1.0);
    put(3, 0, vec4f(skull, hs));
    put(3, 1, vec4f(f, laid));
    put(3, 2, vec4f(u, 1.0 - sat(r4.x)));
    put(3, 3, vec4f(s, mood.z));
    grow(skull, (0.32 + 0.16 * max(cat.ears - 0.6, 0.0) + 0.05 * cat.ear_tufts) * hs);

    // ---- Legs
    let stout = cat.legs;
    let hefty = mix(1.0, cat.legs, 0.45);
    let pad = 0.050 * mix(1.0, cat.legs, 0.85);
    var raised = 0.0;
    for (var i = 0; i < 4; i++) {
        let p = take(5, i);
        let q = take(6, i);
        let k = select(-1.0, 1.0, (i & 1) == 1);
        let c = i * 4;
        // A paw raised to the head stays with the head.
        let to_face = take(5, 4 + i);
        let on_face = skull + (s * to_face.x + u * to_face.y + f * to_face.z) * hs - up * pad;
        var foot = mix(p.xyz, on_face, to_face.w);
        // Stretched out on its side, one foreleg rests on the other, as thick as they are.
        let flat = select(0.0, q.w, i > 1);
        foot.y += flat * (foot.y - ledge) * (17.0 * pad - 1.0);
        let to_skull = normalize(skull - foot - up * pad);
        if (i > 1) {
            // Fore: the shoulder blade slides after the paw.
            var top = chest + across_c * 0.085 * k - up * 0.03 - axis * 0.01;
            let way = foot - top;
            let far = length(way);
            top += way / max(far, 1e-3) * clamp((far - 0.73) * 0.7, 0.0, 0.16);
            let near = smoothstep(-0.05, 0.05, top.z + 0.3 * (foot.z - top.z) - o.z);
            let away = normalize(foot - top + vec3f(0.0, -0.001, 0.0));
            // In the air the wrist bends and the paw points down.
            let hang = q.y;
            let heel = foot + up * mix(0.085, 0.085, hang) - ahead * mix(0.018, 0.055 * hang, hang);
            let lies = q.x;
            var wrist = mix(heel, foot + up * 0.05 - ahead * 0.10, lies);
            // At the face the paw goes on from the forearm and bends in.
            let arm = normalize(foot + up * pad - (chest + ahead * 0.16 - up * 0.10 + across_c * 0.16 * k));
            wrist = mix(wrist, foot + up * pad - arm * 0.10, q.z);
            // Over the ear the paw bends in across the head; the forearm stays outside of it.
            let reach_over = to_face.w * soft((to_face.y - 0.02) / 0.10);
            wrist = mix(wrist, foot + up * pad + (s * k * 0.080 - u * 0.055 + f * 0.030), reach_over);
            // Lying on the ledge, forearm, wrist and paw make one line.
            let along_l = normalize(vec3f(foot.x - top.x, 0.0, foot.z - top.z) + vec3f(1e-4, 0.0, 0.0));
            wrist = mix(wrist, foot + up * pad - along_l * 0.10, flat);
            var elbow = joint(top, wrist, 0.35, 0.355, -ahead);
            // Wiping over the ear the elbow stands out to the side.
            let wiping = to_face.w * soft((abs(to_face.x) - 0.05) / 0.13);
            if (wiping > 0.0) {
                let way_w = normalize(wrist - top);
                let out = ahead * 0.60 + across_c * 0.40 * k - up * 0.60;
                let bent = sqrt(max(0.35 * 0.35 - 0.25 * dot(wrist - top, wrist - top), 0.0));
                elbow = mix(elbow, 0.5 * (top + wrist) + normalize(out - way_w * dot(out, way_w)) * bent, wiping);
            }
            elbow = mix(elbow, wrist - along_l * 0.33 + up * 0.012, flat);
            // Lying down, the elbows stay on the ledge.
            if (state.w < 2.5) { elbow.y = max(elbow.y, ledge + 0.055); }
            limb(c, top, elbow, 0.122 * stout, 0.062 * stout, near);
            limb(c + 1, elbow, wrist, 0.062 * stout, 0.046 * stout, near);
            raised = max(raised, q.z);
            limb(c + 2, wrist, foot + up * pad, 0.047 * stout, pad, near);
            var point = normalize(ahead * mix(1.0, 0.55, hang) - up * 0.8 * hang);
            point = normalize(mix(mix(point, arm * 0.6 + to_skull * 0.6, q.z), along_l, flat) + vec3f(0.0, 1e-4, 0.0));
            limb(c + 3, foot + up * pad, foot + up * pad * 0.86 + point * pad * 1.25, pad, pad * 0.86, near);
        } else {
            let top = hips + across_h * 0.085 * k * (1.0 - 0.6 * mood.w) - axis * 0.02 - up * 0.01;
            let ball = foot + up * pad * 0.92;
            let way = top - ball;
            let far = length(way);
            // The heel: up and back; flat while it sits; in line with a leg that pushes off.
            let line = smoothstep(0.72, 1.0, far);
            var tilt = 0.38;
            let straight = atan2(-dot(way, ahead), max(way.y, 0.06));
            tilt = mix(tilt, mix(1.46, straight, 0.3), 0.65 * q.y);
            // A trailing leg straightens all the way through the hock before it folds.
            tilt = mix(tilt, straight, line);
            tilt = mix(tilt, 1.47, max(q.x, soft(q.w * 8.0)));
            // Legs stretched out on the ledge turn over sideways, not over the top.
            var shin = up * cos(tilt) - ahead * sin(tilt);
            shin = mix(shin, ahead * 0.98 + up * 0.18, q.w) - vec3f(0.0, 0.0, 3.2 * q.w * (1.0 - q.w));
            shin = normalize(shin);
            // Raised to the head: foot and shank run up along the chest and the neck.
            shin = normalize(mix(shin, normalize(-up * 0.90 - ahead * 0.20 - level * 0.22 * k), q.z) + vec3f(0.0, 0.0, 1e-4));
            let heel = ball + shin * 0.265;
            var knee = joint(top, heel, 0.36, 0.365, ahead);
            if (mood.w > 0.0) {
                // Over on its hip the knee points forward along the ledge and towards the audience.
                let half = 0.5 * (top + heel);
                let out = ahead * 0.55 - up * 0.25 + vec3f(0.0, 0.0, 0.80);
                let line_way = normalize(heel - top);
                let bent = sqrt(max(0.36 * 0.36 - 0.25 * dot(heel - top, heel - top), 0.0));
                let across_line = out - line_way * dot(out, line_way);
                let aside = half + across_line / max(length(across_line), 0.4) * bent;
                knee = mix(knee, aside, soft(mood.w * 2.0));
                knee.y = mix(knee.y, knee.y - 0.5 * (knee.y - top.y + sqrt((knee.y - top.y) * (knee.y - top.y) + 0.004)) + 0.02, soft(mood.w * 4.0));
                knee.y = max(knee.y, ledge + 0.09);
            }
            if (q.z > 0.0) {
                // The thigh lies along the flank, the knee beside the elbow.
                let line_way = normalize(heel - top);
                let out = ahead * 0.85 + level * 0.40 * k;
                let bent = sqrt(max(0.36 * 0.36 - 0.25 * dot(heel - top, heel - top), 0.0));
                knee = mix(knee, 0.5 * (top + heel) + normalize(out - line_way * dot(out, line_way)) * bent, q.z);
            }
            // Folded, the knee stands up beside the belly.
            knee = mix(knee, top + ahead * 0.23 + up * 0.10 * (1.0 - mood.w), q.x);
            let near = smoothstep(-0.05, 0.05, top.z);
            limb(c, top + ahead * 0.02, knee, mix(0.165, 0.180, q.x) * hefty, mix(0.092, 0.135, q.x) * hefty, near);
            limb(c + 1, mix(knee, ball, 0.35 * q.x), heel, 0.090 * hefty, 0.048 * stout, near);
            limb(c + 2, heel, ball, 0.046 * stout, pad * 0.92, near);
            var point = normalize(ahead * mix(1.0, 0.45, q.y) - up * 0.8 * q.y);
            point = mix(point, -shin - up * 0.25, q.w);
            point = normalize(mix(point, to_skull * 0.30 - shin * 0.8, q.z) + vec3f(0.0, 1e-4, 0.0));
            limb(c + 3, ball, ball + point * pad * 1.35 - up * pad * 0.08, pad * 0.92, pad * 0.82, near);
        }
    }

    put(3, 4, vec4f(mood.x, mood.y, 0.0, raised));
    put(3, 5, vec4f(cat.fur, cat.ruff, cat.tail_fur, cat.trousers));
    put(3, 6, vec4f(cat.legs, cat.build, cat.ears, cat.ear_tufts));

    // ---- Tail: each part follows the hips a little later than the one before
    let spot = take(7, 2);
    let root_way = normalize(hips - middle);
    var at = hips + root_way * 0.12 + back * 0.055;
    var knot: array<vec3f, 7>;
    knot[0] = at;
    let part_l = 1.22 * params.tail / 12.0;
    for (var i = 0; i < 12; i++) {
        let along = f32(i) / 12.0;
        let late = -0.8 - 20.0 * along;
        let t3 = calm(3, late, 2.0);
        let was = calm(0, late, 2.0);
        let hip = calm(1, late, 2.0);
        let next = calm(1, late + 1.5, 1.5);
        let prev = calm(1, late - 1.5, 1.5);
        let next0 = calm(0, late + 1.5, 1.5);
        let prev0 = calm(0, late - 1.5, 1.5);
        let v = vec2f(next0.x - prev0.x + (next.x - prev.x) * cos(was.y), next.y - prev.y) / 0.06;
        let rise = atan2(was.w - hip.y, max(was.z - hip.x, 0.05));
        let beat = 2.0 * PI * (time.w - along * 0.72);
        let sway = t3.z * (sin(beat * 0.5) + 0.35 * sin(beat * 0.75 + 1.0)) * (0.3 + 1.6 * along);
        // Lying on the ledge, only the tip moves.
        var a = t3.x - 0.45 * rise * (1.0 - t3.w) + t3.y * along * 3.2 * mix(1.0, 2.2 * along * along, t3.w) + sway;
        let back_way = -vec3f(cos(was.y), 0.0, sin(was.y));
        // It droops where no ledge carries it.
        let carried = smoothstep(spot.x - 0.30, spot.x + 0.10, at.x) * smoothstep(spot.y + 0.30, spot.y - 0.10, at.x);
        a = mix(a, -1.25, t3.w * (1.0 - carried) * (0.45 + 0.55 * along));
        // Where one does, it sinks until it lies.
        a -= t3.w * carried * 1.3 * smoothstep(0.0, 0.16, at.y - ledge - thick(along)) * (1.0 - 0.8 * along);
        var way = back_way * cos(a) + up * sin(a);
        let drag = v * 0.05 * (0.35 + along);
        way = normalize(way - vec3f(drag * min(1.0, 1.1 / max(length(drag), 1e-3)), 0.0));
        way = normalize(mix(root_way + back * 0.2, way, 0.45 + 0.55 * sat(f32(i) * 0.5)));
        var to = at + way * part_l;
        let r = thick(along);
        let on_ledge = smoothstep(spot.x - 0.30, spot.x + 0.10, to.x) * smoothstep(spot.y + 0.30, spot.y - 0.10, to.x)
            * smoothstep(ledge - 0.12, ledge, at.y);
        to.y = mix(to.y, max(to.y, ledge + r), t3.w * on_ledge);
        at = to;
        grow(at, 0.10 + 0.12 * cat.tail_fur);
        // Six knots; between them run five smooth curves.
        if ((i & 1) == 1) { knot[(i + 1) / 2] = at; }
    }

    for (var k = 1; k < 6; k++) {
        var from_p = 0.5 * (knot[k - 1] + knot[k]);
        var to_p = 0.5 * (knot[k] + knot[k + 1]);
        if (k == 1) { from_p = knot[0]; }
        if (k == 5) { to_p = knot[6]; }
        put(0, 15 + k, vec4f(from_p, thick(tail_part(f32(k) - 0.5))));
        put(1, 15 + k, vec4f(to_p, thick(tail_part(f32(k) + 0.5))));
        put(2, 15 + k, vec4f(knot[k], 1.0));
    }

    put(4, 0, vec4f(low.xy, high.xy));
    // Where the ledge carries it, nothing hangs below: from, to and height.
    put(4, 4, vec4f(low.z, high.z, select(0.0, 1.0, state.w < 2.5), ledge));
    put(4, 5, vec4f(spot.xy, 0.0, 0.0));
    put(4, 1, vec4f(1.0, state.x, state.y, state.z));
    put(4, 2, vec4f(r0.x, (chest.y + hips.y) * 0.5, r0.y, r4.w));
    put(4, 3, vec4f(state.w, ledge, time.y, time.z));
}
