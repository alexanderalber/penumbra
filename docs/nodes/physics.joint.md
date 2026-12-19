## What it is for

Use `physics.joint` to make bodies hang on each other: a pendulum, a chain, a puppet.
Connect the node to a `joint` input of `physics.rigid_bodies`. Each connection adds a free
input for another joint.

A joint ties body b to a place in the room, or to body a. Body b is always a body of a group.
The solver moves the bodies, and the joint keeps them together.

A joint never puts a body back to its start. You can change its params while the bodies move.

## The four types

- **`ball`:** the two anchors stay together. The bodies turn every way about that place, like an
  arm in its shoulder.
- **`hinge`:** the anchors stay together, and the bodies turn about `axis` only, like a door.
  `angle_min` and `angle_max` limit how far, like an elbow.
- **`fixed`:** the two bodies hold each other rigidly and move as one piece.
- **`rope`:** the anchors are at most `length` apart. They may come nearer, and the rope is then
  slack. The rope itself is not drawn.

## Which body

**The group** is the number of the group's `bodies` input on the solver: 0 for `bodies0`.

**The body** is its row in the group's table, counted from 1. The row of column names does not
count. `body_b` 3 is the third body.

**What it hangs on** is set by `a`. With `world` it is the place in `point`, in metres. With `body`
it is the body `body_a` of `group_a`. That body may be in the same group or in another one.

## Where the joint holds a body

`anchor_a` and `anchor_b` are places on the bodies. They are measured from the origin of the
model, before the size from the table. A box of 1 m reaches from -0.5 to 0.5 along each axis, so
0 0 0.5 is its top. This stays its top when the table makes the box longer with `sz`. An anchor may
lie outside the body.

Place the bodies so that the anchors of each joint meet at the start. If they are apart, the joint
pulls them together, at about 10 m/s at first. Nothing is flung, but the bodies push aside what is
in their way.

## A pendulum

A rod of 2 m swings from a hook 3 m above the floor.

1. `table.text` with `format` `csv`. The rod starts level, beside the hook:

   ```csv
   tx,tz,ry
   1,3,-90
   ```

2. `geo.primitive` with `size` 0.1 0.1 2: an upright rod.
3. `physics.bodies` with `shape` `box`. Connect the table to `table` and the rod to `model`.
4. `physics.joint` with `point` 0 0 3 and `anchor_b` 0 0 1, the upper end of the rod.
5. Connect the group to `bodies0` and the joint to `joint0` of `physics.rigid_bodies`.

The rod swings from side to side. With `damping` at 0 on the solver it goes on for minutes.

A ball joint lets the rod swing every way when something hits it. With `type` `hinge` it swings about
`axis` only.

To move the hook, bind `point` to a channel. The rod swings after it.

## A chain

Twelve links hang from a point. One joint node ties them all.

1. `table.text` with `format` `csv`. The links start level, end to end:

   ```csv
   tx,tz,ry
   0.125,4,-90
   0.375,4,-90
   0.625,4,-90
   0.875,4,-90
   1.125,4,-90
   1.375,4,-90
   1.625,4,-90
   1.875,4,-90
   2.125,4,-90
   2.375,4,-90
   2.625,4,-90
   2.875,4,-90
   ```

2. `geo.primitive` with `size` 0.08 0.08 0.25: one link, upright.
3. `physics.bodies` with `shape` `box`. Connect the table to `table` and the link to `model`.
4. `physics.joint` with `connect` `chain`, `point` 0 0 4, `anchor_b` 0 0 0.125 and `link`
   0 0 -0.125.
5. Connect the group to `bodies0` and the joint to `joint0` of `physics.rigid_bodies`. Set
   `damping` to 0.3 to let the chain come to rest.

`connect` `chain` ties the first link to what `a` says, and each link to the next row of the
table. `anchor_b` is the end each link hangs by. `link` is the end it holds the next one with. A longer
table makes a longer chain.

- **A chain that lies free:** set `a` to `none`.
- **Several chains in one group:** one joint node per chain. `body_b` is its first link, `count` the
  number of its links.
- **A weight at the end:** a second group with one ball of 0.4 m, `shape` `sphere`, and a second
  joint. The ball starts at `tx` 3 and `tz` 3.8. Set the `a` of its joint to `body`, `body_a` to 12, `anchor_a` to 0 0 -0.125, `group_b` to 1 and
  `anchor_b` to 0 0 0.2.

A `rope` as a chain ties the links loosely, each at most `length` from the last.

## A puppet

Ten boxes hang by three threads from a bar. Two LFOs tilt the bar and move it from side to side. The
puppet lifts its hands in turn and sways.

1. The parts: `table.text` with `format` `csv`. Each row is a box of 1 m, sized by `sx sy sz`.

   ```csv
   tx,tz,sx,sy,sz
   0,1.95,0.28,0.28,0.3
   0,1.5,0.5,0.25,0.6
   -0.33,1.6,0.12,0.12,0.4
   0.33,1.6,0.12,0.12,0.4
   -0.33,1.2,0.1,0.1,0.4
   0.33,1.2,0.1,0.1,0.4
   -0.15,0.95,0.16,0.16,0.5
   0.15,0.95,0.16,0.16,0.5
   -0.15,0.45,0.13,0.13,0.5
   0.15,0.45,0.13,0.13,0.5
   ```

   The rows are: head, trunk, two upper arms, two forearms, two thighs, two shins.

2. `physics.bodies` with `shape` `box`. Connect the table to `table`, a `geo.primitive` box of 1 m
   to `model`, and the group to `bodies0` of the solver.
3. The bar: a `chan.lfo` with `name` `ry`, `amplitude` 20 and `rate` 0.4. A second one with
   `name` `tx`, `amplitude` 0.6 and `rate` 0.15. A `chan.constant` with `rows` 4: `tz` 3.2, `sx`
   1.4, `sy` 0.08 and `sz` 0.08. A `chan.merge` of the three goes into `table.from_chan`.
4. A second `physics.bodies` with `mode` `driven` and `shape` `box`. Connect the table of step 3 to
   `table`, the same `geo.primitive` to `model`, and the group to `bodies1` of the solver.
5. The joints: `table.text` with `format` `csv`, connected to `joint0` of the solver. A row is a
   joint.

   ```csv
   type,group_a,body_a,group_b,body_b,ax,az,bz,dx,angle_min,angle_max,length
   ball,0,2,0,1,0,0.5,-0.5,,,,
   ball,0,2,0,3,-0.66,0.5,0.5,,,,
   ball,0,2,0,4,0.66,0.5,0.5,,,,
   hinge,0,3,0,5,0,-0.5,0.5,1,-140,0,
   hinge,0,4,0,6,0,-0.5,0.5,1,-140,0,
   ball,0,2,0,7,-0.3,-0.5,0.5,,,,
   ball,0,2,0,8,0.3,-0.5,0.5,,,,
   hinge,0,7,0,9,0,-0.5,0.5,1,0,140,
   hinge,0,8,0,10,0,-0.5,0.5,1,0,140,
   rope,1,1,0,1,0,-0.5,0.5,,,,1.1
   rope,1,1,0,5,-0.5,-0.5,-0.5,,,,1.8
   rope,1,1,0,6,0.5,-0.5,-0.5,,,,1.8
   ```

   The rows are: neck, two shoulders, two elbows, two hips, two knees, then the threads to the head
   and the hands.

6. On the solver set `damping` to 0.5, `spin_damping` to 1 and `substeps` to 2.

The puppet faces along -y, towards a camera at 0 -6 2. Its elbows bend forwards, its knees
backwards.

Any driven group can hold the threads. With one body per tracked hand, each hand pulls on its own
thread.

## Angles of a hinge

A hinge is at 0 degrees where body b is turned as body a is. `turn` sets another place for 0:
degrees about x, then y, then z. With `a` at `world`, 0 degrees is the body unturned in the room.

Angles count counterclockwise, seen from where `axis` points to. `axis` is a direction in the space
of body a, or of the room with `a` at `world`.

`turn` sets how a `fixed` joint holds body b as well. In a chain `turn` counts for every link
against the one before it.

## Bodies that your table moves

Body a may belong to a `driven` or a `fixed` group. This is how a chain hangs from a tracked hand,
or a lamp from a ceiling that your table places. The driven body pulls what hangs on it, and is not pulled back.

**Jumps.** A driven body that moves farther than `jump` in one frame is put at its new place at
once. What hangs on it alone is put there with it, in the pose it has, so nothing is swept through
the scene. If it also hangs on something that stayed, it stays too, and its joints then pull it
together again. The `point` of a joint jumps in the same way.

One end of every joint must be a body of a `dynamic` group. The solver warns about a joint between
two bodies that it does not move.

## When bodies come and go

A joint waits while one of its bodies is missing, and holds again as soon as the body is back. This
covers a group that starts over, a group that was switched off, and bodies that the solver left out
because the world was full. After a restart of one group the joint pulls its bodies back to the
others, as at a start with anchors apart.

A joint that names a row or a group that does not exist does nothing. The solver's warning says which
input and which row of the joint table it is.

## What else acts on tied bodies

- **Collisions.** The two bodies of one joint pass through each other, so links can meet end to end.
  They collide with everything else, with the link after next too. `collide` makes the two collide as
  well. Leave room between their shapes then: a joint that holds two bodies inside each other wins
  over the collision.
- **`plane` on the solver.** A joint holds within the plane only. Bodies at different depths keep
  their depths. Every hinge turns about the plane's normal, whatever its `axis` is.
- **Fields, `accelerations`, `targets`.** They move tied bodies as they move free ones. A `targets` row
  for one body of a puppet pulls that body to its place, and the rest follows.
- **Rest.** A chain that hangs still goes to sleep and costs next to nothing. It wakes when a body
  it hangs on moves, when a joint changes and when something hits it.

## How firm a joint is

The solver closes small gaps step by step, so a joint gives a little under load. In a chain of 20
links of 0.25 m that swings hard, the gaps stay under 1 cm. A weight at the end makes them wider, about this much:

| weight at the end | `substeps` 1 | `substeps` 4 |
|---|---|---|
| 10 times a link | 2.5 cm | under 1 cm |
| 100 times a link | 6 cm | 1 cm |
| 1000 times a link | the chain comes apart | 5 cm |

A light chain with a very heavy weight, from about 500 times a link on, thrashes about at
`substeps` 1.

For firmer joints raise `substeps`, raise `density` of the links, or make fewer and larger links.
The solver spends twice the iterations on tied bodies and on what they touch.

## A table of joints

A `joint` input takes any table with these columns in its first row. Each further row is a joint,
or a chain. An empty cell counts as a missing column.

| column | param | when the column is missing |
|---|---|---|
| `type` | `ball`, `hinge`, `fixed` or `rope`, or 0 to 3 | `ball` |
| `connect` | `pair`, `chain` or `rows`, or 0 to 2 | `pair` |
| `a` | `world`, `body` or `none`, or 0 to 2 | `body` when the table has `group_a` or `body_a`, otherwise `world` |
| `group_a`, `body_a` | the body that b hangs on | 0 and 1 |
| `group_b`, `body_b` | the body that hangs | 0 and 1 |
| `count` | how many bodies a chain or `rows` ties, 0 for all | 0 |
| `px`, `py`, `pz` | `point`, in metres | 0 0 3 |
| `ax`, `ay`, `az` | `anchor_a` | 0 0 -0.5 |
| `bx`, `by`, `bz` | `anchor_b` | 0 0 0.5 |
| `lx`, `ly`, `lz` | `link` | 0 0 -0.5 |
| `dx`, `dy`, `dz` | `axis` | 0 1 0 |
| `rx`, `ry`, `rz` | `turn`, in degrees | 0 0 0 |
| `angle_min`, `angle_max` | degrees | -180 and 180 |
| `length` | of a rope, in metres | 1 |
| `collide` | on above 0.5 | 0 |

A table that has one column of a group of three, such as `az`, has 0 in the two others.

The table needs a `body_b`, a `group_b` or a `connect` column. A table without any of them is taken
for a mistake, and the solver says so. A row with a cell that is not a number, or with a word
that is no choice, is left out. The solver names the first such row and counts the others.

## Limits

- **Joints:** 4000 in all inputs together. The solver warns when it leaves some out.
- **Anchors:** at most 1000 m from the origin of the model.
- **Breaking and driving:** a joint does not break, whatever pulls on it. It has no motor. A hinge
  has no friction of its own: `spin_damping` on the solver slows it.
