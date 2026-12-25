"""Writes pose_0.obj to pose_59.obj: a wireframe horse in 60 poses of one gallop stride.

Every edge of a face is drawn as a line, so the faces are the drawing: they are cut where a line
should describe the form (shoulder blade, girth, flank, thigh, jaw) and joined into larger, bent
polygons where one would only add noise.

The shape is one closed skin, modelled once in a standing pose (`TRUNK`, `FORE_RINGS`,
`HIND_RINGS`; the right half, mirrored) and bent by bones. Mane, forelock and tail are locks of
hair, each a chain that trails behind the movement of its root.

The stride is a transverse gallop on the left lead, in the order Muybridge photographed: right
hind, left hind, right fore, left fore, then all four legs are off the ground, gathered under the
body. A hoof on the ground moves back under the body at an even pace, `STRIDE` metres per stride,
so a horse moved forwards by `STRIDE` per stride does not slide on its floor. A hoof in the air
never moves backwards over the floor: it leaves with the floor's speed, folds up, comes forward in
one sweep and is set down with the floor's speed again. The legs are solved from the hoof up to
the shoulder and the hip.

A horse 1.6 m to the withers, in metres, z up, the nose towards +y, the origin on the ground under
the middle of the body. Run with no arguments; the files land next to this script. Standard
library only.
"""

import math
from pathlib import Path

HERE = Path(__file__).resolve().parent
# pose.wgsl compares with the same number, and the network has a geo.file for each.
POSES = 60
# Metres the horse moves forwards in one stride: floor_animal's run.wgsl takes this number. At
# the stage's 0.5 m per beat, turned 30 degrees, that is a stride per 4 beats.
STRIDE = 2.31
TAU = 2.0 * math.pi

# ---------------------------------------------------------------- the standing horse

# The right half of trunk, neck and head: columns from the tail to the muzzle, each running from
# the top line (row 0) over the flank to the underline (row 6). Points are (x, y, z); rows 0 and 6
# lie on the middle line, which the lips close at the front. The columns lean with what lies under
# the skin: the thigh, the ribs, the shoulder blade, the jaw.
TRUNK = [
    # 0 the cleft between the thighs, a single point
    [(0, -.785, 1.26)],
    # 1 side of the tail over the point of the buttock down the back of the thigh
    [(0, -.68, 1.545), (.06, -.70, 1.52), (.115, -.795, 1.415), (.145, -.832, 1.28), (.165, -.785, 1.075), (.055, -.70, 1.035), (0, -.62, 1.045)],
    # 2 croup over the hip joint down the middle of the thigh
    [(0, -.52, 1.595), (.095, -.535, 1.575), (.205, -.59, 1.455), (.255, -.60, 1.215), (.232, -.565, 1.005), (.07, -.53, .985), (0, -.48, 1.015)],
    # 3 point of the hip down the front of the thigh to the stifle
    [(0, -.33, 1.578), (.12, -.345, 1.562), (.245, -.36, 1.455), (.250, -.315, 1.150), (.205, -.330, .975), (.085, -.355, .985), (0, -.34, 1.005)],
    # 4 flank
    [(0, -.13, 1.535), (.10, -.13, 1.52), (.22, -.12, 1.42), (.255, -.11, 1.24), (.195, -.13, 1.07), (.11, -.15, .995), (0, -.15, .97)],
    # 5 ribs
    [(0, .06, 1.52), (.09, .055, 1.50), (.215, .06, 1.40), (.275, .08, 1.18), (.225, .06, .985), (.12, .04, .91), (0, .04, .895)],
    # 6 behind the withers down to the elbow
    [(0, .24, 1.575), (.07, .23, 1.545), (.185, .23, 1.41), (.25, .26, 1.18), (.205, .30, .985), (.09, .30, .905), (0, .25, .880)],
    # 7 withers down the shoulder blade to the forearm
    [(0, .40, 1.61), (.06, .40, 1.575), (.165, .44, 1.42), (.235, .49, 1.20), (.215, .43, .955), (.075, .42, .91), (0, .43, .905)],
    # 8 base of the crest to the point of the shoulder
    [(0, .54, 1.65), (.05, .55, 1.61), (.125, .60, 1.45), (.185, .70, 1.19), (.175, .56, .985), (.075, .55, .95), (0, .64, .985)],
    # 9 where the neck leaves the chest
    [(0, .68, 1.755), (.04, .69, 1.72), (.10, .74, 1.565), (.125, .79, 1.37), (.095, .83, 1.15), (.05, .843, 1.137), (0, .845, 1.135)],
    # 10 middle of the neck
    [(0, .83, 1.875), (.035, .84, 1.84), (.075, .89, 1.70), (.085, .93, 1.55), (.06, .95, 1.385), (.035, .961, 1.372), (0, .963, 1.37)],
    # 11 behind the throat
    [(0, .975, 1.95), (.035, .985, 1.92), (.062, 1.02, 1.81), (.065, 1.04, 1.71), (.045, 1.055, 1.585), (.03, 1.064, 1.574), (0, 1.065, 1.572)],
    # 12 poll, cheek and jowl
    [(0, 1.105, 1.965), (.04, 1.11, 1.95), (.075, 1.12, 1.87), (.082, 1.125, 1.755), (.054, 1.132, 1.612), (.035, 1.137, 1.599), (0, 1.138, 1.597)],
    # 13 forehead and eye
    [(0, 1.271, 1.881), (.052, 1.271, 1.87), (.081, 1.26, 1.803), (.075, 1.249, 1.715), (.047, 1.232, 1.598), (.031, 1.232, 1.584), (0, 1.232, 1.581)],
    # 14 bridge of the nose
    [(0, 1.393, 1.753), (.036, 1.393, 1.742), (.052, 1.371, 1.692), (.052, 1.349, 1.637), (.037, 1.321, 1.57), (.026, 1.318, 1.559), (0, 1.316, 1.557)],
    # 15 nostrils
    [(0, 1.532, 1.604), (.031, 1.532, 1.593), (.052, 1.515, 1.554), (.047, 1.493, 1.515), (.036, 1.465, 1.482), (.021, 1.449, 1.465), (0, 1.443, 1.459)],
    # 16 lips
    [(0, 1.565, 1.543), (0, 1.565, 1.537), (0, 1.56, 1.515), (0, 1.548, 1.493), (0, 1.526, 1.465), (0, 1.515, 1.454), (0, 1.498, 1.443)],
]
# The columns that are drawn, and the rows with a line along the body from there to the next one.
# Points between them still bend the faces.
# The faces behind column 1 and at the thigh are made in `skin`: the lines of the thigh run on into the
# hind leg without a stop.
SPANS = [(1, (0, 2, 3)), (2, (0, 2, 3)), (3, (0, 2, 4, 6)), (4, (0, 2, 4, 6))]
SPANS += [(6, (0, 2, 3, 4, 5, 6)), (7, (0, 2, 3, 4, 5, 6))]
SPANS += [(c, (0, 2, 3, 4, 6)) for c in (8, 9, 10)]
SPANS += [(c, (0, 2, 4, 6)) for c in (11, 12, 13, 14, 15)]

# Legs: rings of six points from the body down: outside back, middle and front, inside front,
# middle and back. The first ring is the hole in the skin (columns first, first + 1, first + 2
# between rows 4 and 5). Then (y, z) of the back and the front edge, the x of the outside and the
# inside, the bone the ring hangs on, and the next bone with its share where the ring lies on a joint.
# "bend" marks a ring that only bends the faces and gets no line.
# The hind feet stand wider than the fore feet, so they pass each other when the legs gather.
FORE_COLUMN = 6
FORE_RINGS = [
    ((.345, .815), (.512, .825), .200, .092, "radius", None),
    ((.374, .550), (.488, .545), .166, .076, "radius", None),
    ((.388, .430), (.468, .430), .148, .076, "cannon", None),
    ((.372, .195), (.448, .215), .130, .060, "cannon", ("pastern", .5)),
    ((.425, .070), (.508, .098), .134, .044, "pastern", ("hoof", .5)),
    ((.425, .0), (.560, .0), .148, .032, "hoof", None),
]
HIND_COLUMN = 1
HIND_RINGS = [
    ((-.690, .865), (-.400, .895), .225, .080, "tibia", ("femur", .4)),
    ((-.752, .715), (-.608, .700), .190, .104, "tibia", None),
    ((-.785, .645), (-.632, .578), .194, .108, "tibia", ("cannon", .5)),
    ((-.737, .490), (-.648, .485), .190, .124, "cannon", "bend"),
    ((-.710, .205), (-.627, .225), .206, .132, "cannon", ("pastern", .5)),
    ((-.655, .070), (-.572, .098), .220, .130, "pastern", ("hoof", .5)),
    ((-.655, .0), (-.522, .0), .232, .120, "hoof", None),
]
# Rings that keep only their corners, so the slim lower leg stays four lines.
FOUR_FROM = 1

# The joints in the standing pose (y, z).
LOIN = (-.27, 1.44)
WITHERS = (.15, 1.35)
NECK_LOW = (.58, 1.40)
NECK_HIGH = (.93, 1.68)
POLL = (1.10, 1.87)
BLADE = (.40, 1.50)
FORE_JOINTS = dict(humerus=(.655, 1.15), radius=(.355, .985), cannon=(.430, .50), pastern=(.410, .205), hoof=(.467, .084))
HIND_JOINTS = dict(femur=(-.53, 1.33), tibia=(-.335, 1.03), cannon=(-.70, .61), pastern=(-.668, .215), hoof=(-.613, .084))
FORE_TOE = (.560, 0.0)
HIND_TOE = (-.522, 0.0)

# How the skin round the shoulder and the thigh follows the leg: (column, row): shares of bones.
# What is left of 1 follows the spine or the neck.
FOLLOW = {
    (6, 2): dict(blade=.3), (6, 3): dict(blade=.45, humerus=.1),
    (7, 1): dict(blade=.3), (7, 2): dict(blade=.65), (7, 3): dict(blade=.6, humerus=.25),
    (8, 2): dict(blade=.4), (8, 3): dict(blade=.65, humerus=.15),
    (6, 4): dict(blade=.2, humerus=.6, radius=.2), (7, 4): dict(blade=.2, humerus=.5, radius=.3),
    (8, 4): dict(blade=.3, humerus=.35, radius=.3),
    (6, 5): dict(blade=.2, humerus=.4, radius=.1), (7, 5): dict(blade=.2, humerus=.4, radius=.2),
    (8, 5): dict(blade=.3, humerus=.3, radius=.2),
    # The skin over the thigh slides less the nearer it is to the croup and the flank.
    (1, 2): dict(femur=.05), (2, 2): dict(femur=.12), (3, 2): dict(femur=.08),
    (1, 3): dict(femur=.3), (2, 3): dict(femur=.6), (3, 3): dict(femur=.7), (4, 3): dict(femur=.12),
    (1, 4): dict(femur=.4, tibia=.15), (2, 4): dict(femur=.6, tibia=.3), (3, 4): dict(femur=.55, tibia=.4),
    (4, 4): dict(femur=.3), (5, 4): dict(femur=.05),
    (1, 5): dict(femur=.45, tibia=.1), (2, 5): dict(femur=.5, tibia=.2), (3, 5): dict(femur=.5, tibia=.25),
    (4, 5): dict(femur=.15),
}
# Columns 8 to 16: shares of the lower neck, the upper neck and the head.
NECK_FOLLOW = {8: (.2, 0, 0), 9: (.65, 0, 0), 10: (.65, .35, 0), 11: (.1, .8, .1), 12: (0, .25, .75)}

# ---------------------------------------------------------------- the gallop

# side (1 right), when the hoof lands, how long it stays down (shares of the stride), how far ahead
# of its standing place the middle of its way on the ground lies, and how high the toe is lifted.
FORELEGS = [(1, .37, .25, .03, .50), (-1, .50, .25, .20, .56)]
HINDLEGS = [(1, .00, .28, -.18, .29), (-1, .11, .28, -.01, .33)]

# Degrees, nose up. Keys (share of the stride, value), repeating.
PITCH = [(.10, 8.0), (.34, 2.0), (.62, -8.0), (.86, -1.0)]
# Metres up and down: lowest on the forelegs, highest as the legs gather.
BOB = [(.12, -.02), (.36, .01), (.62, -.045), (.89, .085)]
# The croup against the ribs: tucked under as the hind legs reach, open as they push off.
TUCK = [(.00, 22.0), (.21, 3.0), (.42, -14.0), (.72, 2.0)]
# Against the part before: the neck reaches out over the forelegs and comes up for the hind legs.
NECK_A = [(.05, 9.0), (.32, -8.0), (.60, -17.0), (.84, 0.0)]
NECK_B = [(.10, 7.0), (.38, -5.0), (.66, -10.0), (.90, 2.0)]
NOD = [(.12, -9.0), (.40, 12.0), (.68, 25.0), (.92, 2.0)]

# A hoof in the air, by the share of its way through it. Its toe goes forwards by a sweep that is
# early (0) or late (1): early reaches further out in front, late trails longer behind.
LATE = dict(fore=.1, hind=.45)
# Degrees against the standing pose, forwards positive: hoof, pastern and, for a foreleg, the bend
# of the knee. The ends of the curves are those of the hoof on the ground.
FORE_AIR = dict(hoof=[(.30, -135), (.55, -105), (.82, -8)], pastern=[(.30, -110), (.55, -85), (.82, -5)],
                knee=[(.38, -112), (.62, -78), (.84, -11)])
HIND_AIR = dict(hoof=[(.32, -94), (.60, -62), (.85, -4)], pastern=[(.32, -66), (.60, -38), (.85, -2)])


def smooth(t):
    t = min(max(t, 0.0), 1.0)
    return t * t * (3.0 - 2.0 * t)


def hermite(t, h, a, b, da, db):
    """The cubic from a to b over a step h, with slopes da and db, at t of 0..1."""
    t2, t3 = t * t, t * t * t
    return (a * (2 * t3 - 3 * t2 + 1) + da * h * (t3 - 2 * t2 + t)
            + b * (3 * t2 - 2 * t3) + db * h * (t3 - t2))


def slope(p, q, r):
    """The slope at key q between its neighbours p and r."""
    before, after = (q[1] - p[1]) / (q[0] - p[0]), (r[1] - q[1]) / (r[0] - q[0])
    w = (q[0] - p[0]) / (r[0] - p[0])
    return before * (1.0 - w) + after * w


def cycle(keys, phase):
    """A smooth repeating curve through keys (share of the stride, value)."""
    n = len(keys)
    ring = [(keys[i % n][0] + i // n, keys[i % n][1]) for i in range(-2, n + 3)]
    phase %= 1.0
    for i in range(1, len(ring) - 2):
        a, b = ring[i], ring[i + 1]
        if a[0] <= phase < b[0]:
            h = b[0] - a[0]
            return hermite((phase - a[0]) / h, h, a[1], b[1],
                           slope(ring[i - 1], a, b), slope(a, b, ring[i + 2]))
    raise ValueError("keys must cover the stride")


def curve(keys, first, last, x):
    """The smoothest curve through keys (x, value) that starts and ends with the given slopes."""
    n = len(keys)
    h = [keys[i + 1][0] - keys[i][0] for i in range(n - 1)]
    rise = [(keys[i + 1][1] - keys[i][1]) / h[i] for i in range(n - 1)]
    # The slopes at the keys, chosen so that the bend of the curve does not jump there.
    over, right = [0.0], [first]
    for i in range(1, n - 1):
        w = 2.0 * (h[i - 1] + h[i]) - h[i] * over[-1]
        right.append((3.0 * (h[i] * rise[i - 1] + h[i - 1] * rise[i]) - h[i] * right[-1]) / w)
        over.append(h[i - 1] / w)
    slopes = [last]
    for i in range(n - 2, -1, -1):
        slopes.insert(0, right[i] - over[i] * slopes[0])
    i = max(k for k in range(n - 1) if keys[k][0] <= x or k == 0)
    return hermite((x - keys[i][0]) / h[i], h[i], keys[i][1], keys[i + 1][1], slopes[i], slopes[i + 1])


class Move:
    """A turn in the y-z plane and a shift: carries points of the standing pose to a bone's place."""

    def __init__(self, turn, pivot, to):
        self.turn = turn
        self.c, self.s = math.cos(turn), math.sin(turn)
        self.pivot, self.to = pivot, to

    def __call__(self, p):
        y, z = p[0] - self.pivot[0], p[1] - self.pivot[1]
        return (self.to[0] + self.c * y - self.s * z, self.to[1] + self.s * y + self.c * z)


def joint(parent, pivot, degrees):
    """A bone turned by `degrees` against its parent about a joint they share."""
    return Move(parent.turn + math.radians(degrees), pivot, parent(pivot))


def spine(phase):
    root = Move(math.radians(cycle(PITCH, phase)), WITHERS, (WITHERS[0], WITHERS[1] + cycle(BOB, phase)))
    low = joint(root, NECK_LOW, cycle(NECK_A, phase))
    high = joint(low, NECK_HIGH, cycle(NECK_B, phase))
    return dict(ribs=root, croup=joint(root, LOIN, cycle(TUCK, phase)), low=low, high=high,
                head=joint(high, POLL, cycle(NOD, phase)))


def sub(a, b):
    return (a[0] - b[0], a[1] - b[1])


def turned(v, a):
    return (v[0] * math.cos(a) - v[1] * math.sin(a), v[0] * math.sin(a) + v[1] * math.cos(a))


def reach(v, a, b):
    """The turns of vectors a and b that make a + b reach v, bending the way they bend already."""
    la, lb = math.hypot(*a), math.hypot(*b)
    d = math.hypot(*v)
    if d >= la + lb or d <= abs(la - lb):
        raise ValueError(f"a leg cannot reach: {d:.3f} m with {la:.3f} and {lb:.3f}")
    bend = math.copysign(1.0, a[0] * b[1] - a[1] * b[0])
    inner = math.acos((la * la + d * d - lb * lb) / (2.0 * la * d))
    to_a = math.atan2(v[1], v[0]) - bend * inner
    turn_a = math.remainder(to_a - math.atan2(a[1], a[0]), TAU)
    rest = sub(v, turned(a, turn_a))
    return turn_a, math.remainder(math.atan2(rest[1], rest[0]) - math.atan2(b[1], b[0]), TAU)


def blade_turn(t):
    """The shoulder blade swings its lower end forwards for the landing (t = 0) and back."""
    return 13.0 * math.cos(TAU * (t + .02))


def grounded(s, fore):
    """Turns of hoof, pastern and knee at s of a hoof's time on the ground."""
    # The heel comes up over the toe at the end; the fetlock sinks under the load before that.
    hoof = -34.0 * max(0.0, (s - .60) / .40) ** 2
    load = math.sin(math.pi * min(max(s, 0.0), 1.0) ** .8) ** 2
    turns = dict(hoof=hoof, pastern=24.0 * load + .9 * hoof)
    if fore:
        # The knee is all but locked until the heel comes up.
        turns["knee"] = -4.0 - 16.0 * max(0.0, (s - .65) / .35) ** 2
    return turns


def through_air(s, share, fore):
    """The same turns at s of a hoof's way through the air."""
    eps = 1e-4
    rate = (1.0 - share) / share
    first, last = grounded(1.0, fore), grounded(0.0, fore)
    before, after = grounded(1.0 - eps, fore), grounded(eps, fore)
    out = {}
    for name, keys in (FORE_AIR if fore else HIND_AIR).items():
        keys = [(0.0, first[name])] + keys + [(1.0, last[name])]
        out[name] = curve(keys, (first[name] - before[name]) / eps * rate, (after[name] - last[name]) / eps * rate, s)
    return out


def toe_place(t, leg, fore):
    """Where the toe is, t of the stride after it landed."""
    _, _, share, ahead, high = leg
    y = (FORE_TOE if fore else HIND_TOE)[0] + ahead + STRIDE * (.5 * share - t)
    if t <= share:
        return (y, 0.0)
    # In the air it still falls back with the floor and is carried forwards by one whole stride.
    s = (t - share) / (1.0 - share)
    early, late = s ** 3 * (10 - 15 * s + 6 * s * s), s ** 4 * (15 - 24 * s + 10 * s * s)
    late = early + (LATE["fore" if fore else "hind"]) * (late - early)
    return (y + STRIDE * late, high * (s / .42) ** 2.0 * ((1.0 - s) / .58) ** 2.76)


def leg_turns(phase, leg, fore):
    """The turns of a leg's bones, solved from the toe up."""
    t = (phase - leg[1]) % 1.0
    share = leg[2]
    turns = grounded(t / share, fore) if t <= share else through_air((t - share) / (1.0 - share), share, fore)
    turns = {name: math.radians(v) for name, v in turns.items()}
    joints, toe0 = (FORE_JOINTS, FORE_TOE) if fore else (HIND_JOINTS, HIND_TOE)
    fetlock = sub(toe_place(t, leg, fore), turned(sub(toe0, joints["hoof"]), turns["hoof"]))
    fetlock = sub(fetlock, turned(sub(joints["hoof"], joints["pastern"]), turns["pastern"]))
    frame = spine(phase)
    if fore:
        shoulder = joint(frame["ribs"], BLADE, blade_turn(t))(joints["humerus"])
        # The upper arm and the lower leg, bent at the knee as given, make the two bones.
        knee = turns.pop("knee")
        lower = turned(sub(joints["pastern"], joints["cannon"]), knee)
        upper = sub(joints["cannon"], joints["radius"])
        rod = (upper[0] + lower[0], upper[1] + lower[1])
        humerus, radius = reach(sub(fetlock, shoulder), sub(joints["radius"], joints["humerus"]), rod)
        return dict(humerus=humerus, radius=radius, cannon=radius + knee, **turns)
    # The hind leg's tendons fold stifle and hock together: thigh and cannon turn as one.
    hip = frame["croup"](joints["femur"])
    thigh, shin = sub(joints["tibia"], joints["femur"]), sub(joints["cannon"], joints["tibia"])
    cannon = sub(joints["pastern"], joints["cannon"])
    femur, tibia = reach(sub(fetlock, hip), (thigh[0] + cannon[0], thigh[1] + cannon[1]), shin)
    return dict(femur=femur, tibia=tibia, cannon=femur, **turns)


def leg_bones(frame, phase, leg, fore):
    turns = leg_turns(phase, leg, fore)
    bones = {}
    if fore:
        bones["blade"] = joint(frame["ribs"], BLADE, blade_turn(phase - leg[1]))
        joints, parent = FORE_JOINTS, bones["blade"]
    else:
        joints, parent = HIND_JOINTS, frame["croup"]
    for name, pivot in joints.items():
        parent = bones[name] = Move(turns[name], pivot, parent(pivot))
    return bones


# ---------------------------------------------------------------- the skin


class Mesh:
    def __init__(self):
        self.verts = []
        self.faces = []

    def point(self, p):
        self.verts.append(p)
        return len(self.verts)

    def face(self, ids):
        """Adds a polygon without repeated corners; what is left of a line is dropped."""
        ids = [v for i, v in enumerate(ids) if v != ids[i - 1]]
        if len(ids) > 2:
            self.faces.append(tuple(ids))

    def write(self, path, header):
        lines = [f"# {header}"]
        lines += [f"v {x:.3f} {y:.3f} {z:.3f}" for x, y, z in self.verts]
        lines += ["f " + " ".join(str(i) for i in f) for f in self.faces]
        path.write_bytes(("\n".join(lines) + "\n").encode("ascii"))


def carried(p, shares):
    """The point p of the standing pose, carried by several bones at once."""
    y = z = 0.0
    for bone, share in shares:
        q = bone(p)
        y, z = y + share * q[0], z + share * q[1]
    return (y, z)


def trunk_shares(column, row, y, frame, legs):
    out = [(legs[name], share) for name, share in FOLLOW.get((column, row), {}).items()]
    left = 1.0 - sum(share for _, share in out)
    if column >= 8:
        low, high, head = NECK_FOLLOW.get(column, (0, 0, 1))
        # The breast stays with the ribs, the crest goes with the neck.
        if column == 8 and row > 2:
            low = 0.0
        if column == 9 and row > 3:
            low = .35
        parts = [("low", low), ("high", high), ("head", head), ("ribs", 1.0 - low - high - head)]
    else:
        croup = 1.0 - smooth((y + .42) / .40)
        parts = [("croup", croup), ("ribs", 1.0 - croup)]
    return out + [(frame[name], left * share) for name, share in parts if share > 0.0]


def skin(mesh, frame, legs):
    """The closed skin: trunk, neck and head, and the four legs growing out of it."""
    grid = {}

    def point(side, c, r):
        x, y, z = TRUNK[c][r]
        key = (side if x else 0, c, r)
        if key not in grid:
            fore, hind = legs[side]
            shares = trunk_shares(c, r, y, frame, {**fore, **hind})
            grid[key] = mesh.point((side * x,) + carried((y, z), shares))
        return grid[key]

    holes = [(FORE_COLUMN, FORE_RINGS, 0), (HIND_COLUMN, HIND_RINGS, 1)]
    for side in (1, -1):
        def add(ids):
            mesh.face(ids if side > 0 else ids[:1] + ids[:0:-1])

        ends = [c for c, _ in SPANS[1:]] + [len(TRUNK) - 1]
        for (c, rows), end in zip(SPANS, ends):
            for a, b in zip(rows, rows[1:]):
                if c in (FORE_COLUMN, FORE_COLUMN + 1) and (a, b) == (4, 5):
                    continue
                ids = ([point(side, c, r) for r in range(a, b + 1)]
                       + [point(side, i, b) for i in range(c + 1, end)]
                       + [point(side, end, r) for r in range(b, a - 1, -1)]
                       + [point(side, i, a) for i in range(end - 1, c, -1)])
                # A face is filled as a fan from its first corner, so it starts on a bend to follow it:
                # on the column between, or on the row between.
                if end > c + 1:
                    ids = ids[-1:] + ids[:-1]
                elif b - a == 2:
                    ids = ids[1:] + ids[:1]
                add(ids)
        # Between the thighs, one face from the back to the front.
        add([point(side, 2, 5), point(side, 1, 5), point(side, 1, 6), point(side, 2, 6),
             point(side, 3, 6), point(side, 3, 5)])
        for first, rings, which in holes:
            bones = legs[side][which]
            bends = {}
            above = [point(side, first + i, 4) for i in range(3)]
            above += [point(side, first + i, 5) for i in (2, 1, 0)]
            for n, (back, front, outer, inner, bone, blend) in enumerate(rings):
                shares = [(bones[bone], 1.0)]
                if blend and blend != "bend":
                    shares = [(bones[bone], 1.0 - blend[1]), (bones[blend[0]], blend[1])]
                back, front = carried(back, shares), carried(front, shares)
                middle = (.5 * (back[0] + front[0]), .5 * (back[1] + front[1]))
                # The middle points stand out, so the ring is round and not a box.
                bulge = .012 if n < FOUR_FROM else 0.0
                around = [(outer - bulge, back), (outer + bulge, middle), (outer - bulge, front),
                          (inner + bulge, front), (inner - bulge, middle), (inner + bulge, back)]
                keep = range(6) if n < FOUR_FROM else (0, 2, 3, 5)
                ring = {i: mesh.point((side * around[i][0],) + around[i][1]) for i in keep}
                corners = list(keep)
                over = dict(enumerate(above)) if n == 0 else over_ring
                for i, k in zip(corners, corners[1:] + corners[:1]):
                    top = [over[j % 6] for j in range(i, k + (6 if k <= i else 0) + 1) if j % 6 in over]
                    if n == 0 and which == 1 and i < 2:
                        # The thigh runs on into the gaskin, bent where it leaves the trunk.
                        add([above[i], ring[i], ring[k], above[k], point(side, first + k, 3),
                             point(side, first + i, 3)])
                    elif blend != "bend":
                        add(bends.get(i, []) + [ring[i], ring[k]] + bends.get(k, []) + top[::-1])
                if blend == "bend":
                    bends = {i: [ring[i]] for i in ring}
                else:
                    over_ring, bends = ring, {}
            add([over_ring[i] for i in reversed(sorted(over_ring))])
    # The back: a face over the cleft from thigh to thigh under the tail, and one below it.
    cleft = point(1, 0, 0)
    mesh.face([cleft] + [point(1, 1, r) for r in (3, 2, 1, 0)] + [point(-1, 1, r) for r in (1, 2, 3)])
    mesh.face([cleft] + [point(-1, 1, r) for r in (3, 4, 5, 6)] + [point(1, 1, r) for r in (5, 4, 3)])


# ---------------------------------------------------------------- hair, ears, eyes


# How many steps of a lock a slanting cut runs along.
CUT = 4


def lock(mesh, root, width, line):
    """One lock of hair as a single outline: from the root (two points) along `line` to its tip."""
    left, right = [root[0]], [root[1]]
    n = len(line)
    for i, (x, y, z) in enumerate(line[:-1]):
        a = line[i - 1] if i else tuple(.5 * (p + q) for p, q in zip(*root))
        b = line[i + 1]
        dy, dz = b[1] - a[1], b[2] - a[2]
        size = math.hypot(dy, dz)
        # Widest a third of the way down, then thinner towards the tip.
        w = width * (1.0 - ((i + 1) / n) ** 1.6)
        ny, nz = -dz / size * w, dy / size * w
        left.append((x, y - ny, z - nz))
        right.append((x, y + ny, z + nz))
    left = [mesh.point(p) for p in left + [line[-1]]]
    right = [mesh.point(p) for p in right] + left[-1:]
    # Cut on long slants, so each face is nearly flat and the cuts read as hair.
    a = b = 0
    while a < n or b < n:
        to_a, to_b = min(b + CUT, n), min(max(b, a) + CUT - 1, n) if b else min(1, n)
        to_a = max(to_a, a)
        mesh.face(left[a:to_a + 1] + right[b:to_b + 1][::-1])
        a, b = to_a, to_b


def strand(start, angle, length, steps, x_out, wave, lag, phase, droop):
    """Points of a chain in the wind: `angle` radians above straight back at the root; a wave
    runs down it once per stride, later and wider towards the tip, and it droops on the way."""
    x, y, z = start
    out = []
    for i in range(steps):
        f = (i + 1) / steps
        a = angle - droop * f + wave * (.35 + f) * math.sin(TAU * (phase - lag * f))
        y -= length / steps * math.cos(a)
        z += length / steps * math.sin(a)
        out.append((x + x_out * f * f, y, z))
    return out


def crest(frame, f):
    """A point on the top line of the neck, f from the withers (0) to the poll (1)."""
    at = 8.0 + 3.85 * f
    c = min(int(at), 11)
    points = []
    for column in (c, c + 1):
        _, y, z = TRUNK[column][0]
        points.append(carried((y, z), trunk_shares(column, 0, y, frame, {})))
    t = at - c
    return tuple(p + (q - p) * t for p, q in zip(*points))


def mane(mesh, frame, phase):
    count = 7
    for i in range(count):
        f = i / count
        a, b = crest(frame, f), crest(frame, f + .95 / count)
        side = 1 if i % 2 else -1
        root = ((0.0,) + b, (0.0,) + a)
        start = (0.0, .5 * (a[0] + b[0]), .5 * (a[1] + b[1]))
        length = .32 + .06 * math.sin(math.pi * f) + .03 * (i % 3)
        angle = math.radians(24.0 - 6.0 * f) + .5 * frame["low"].turn
        line = strand(start, angle, length, 4, side * .035, .38, .50, phase - .1 - .25 * (1 - f), .95)
        lock(mesh, root, .036, line)
    # The forelock, blown back between the ears.
    head = frame["head"]
    a, b = head((1.135, 1.962)), head((1.175, 1.94))
    line = strand((0.0,) + b, math.radians(35.0), .13, 3, .0, .3, .4, phase - .1, .5)
    lock(mesh, ((0.0,) + b, (0.0,) + a), .016, line)


def tail(mesh, frame, phase):
    """The dock goes on in the line of the croup and lifts; the locks leave along its length."""
    croup = frame["croup"]
    dock = [croup((-.675, 1.549))]
    lift = math.radians(5.0) * math.sin(TAU * (phase - .55)) + .8 * croup.turn
    for i in range(4):
        a = math.radians(-26.0 + 13.0 * i) + lift
        dock.append((dock[-1][0] - .042 * math.cos(a), dock[-1][1] + .042 * math.sin(a)))
    # x at the tip, where on the dock, degrees at the root, length, width, lag
    locks = [(.02, 3, 20, .84, .055, .50), (-.06, 2, 10, .84, .052, .54),
             (.06, 1, 0, .78, .05, .58), (-.02, 0, -12, .68, .045, .62)]
    for x, at, angle, length, width, lag in locks:
        (y0, z0), (y1, z1) = dock[at], dock[at + 1]
        # Each lower lock starts a little further under the dock.
        under = .012 * (3 - at)
        top, low = (.2 * x, y1, z1 - under), (.2 * x, y0, z0 - under - .012)
        line = strand((.2 * x, y1, z1 - under - .006), math.radians(angle) + .8 * croup.turn, length, 8,
                      .8 * x, .36, lag, phase - .55, 1.0)
        lock(mesh, (top, low), width, line)


def ears_and_eyes(mesh, frame):
    head = frame["head"]
    for side in (1, -1):
        def at(x, y, z):
            return mesh.point((side * x,) + head((y, z)))

        def add(ids):
            mesh.face(ids if side > 0 else ids[::-1])

        back, out, front, inside = at(.040, 1.085, 1.945), at(.068, 1.115, 1.925), at(.045, 1.145, 1.945), at(.022, 1.115, 1.96)
        middle = [at(.045, 1.075, 2.01), at(.075, 1.10, 2.00), at(.052, 1.13, 2.01)]
        tip = at(.05, 1.105, 2.115)
        add([out, back, middle[0], tip, middle[1]])
        add([front, out, middle[1], tip, middle[2]])
        add([back, inside, front, middle[2], tip, middle[0]])
        # The eye: an almond just off the skin.
        add([at(.085, 1.226, 1.817), at(.087, 1.210, 1.845), at(.084, 1.172, 1.850), at(.086, 1.188, 1.821)])


def pose(phase):
    mesh = Mesh()
    frame = spine(phase)
    legs = {side: [None, None] for side in (1, -1)}
    for which, group in enumerate((FORELEGS, HINDLEGS)):
        for leg in group:
            legs[leg[0]][which] = leg_bones(frame, phase, leg, which == 0)
    skin(mesh, frame, legs)
    ears_and_eyes(mesh, frame)
    mane(mesh, frame, phase)
    tail(mesh, frame, phase)
    return mesh


def main():
    for k in range(POSES):
        mesh = pose(k / POSES)
        out = HERE / f"pose_{k}.obj"
        mesh.write(out, f"floor_animal: a galloping horse, pose {k} of {POSES} (written by animal.py)")
        print(f"{out.name}: {len(mesh.verts)} points, {len(mesh.faces)} faces")


if __name__ == "__main__":
    main()
