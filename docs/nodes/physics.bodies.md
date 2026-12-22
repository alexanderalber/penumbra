## What it is for

Use `physics.bodies` to define one group of objects for the `physics.rigid_bodies`
solver. A table sets their positions and a model determines how they look. Choose
how they move (`mode`), which shape the solver uses for collisions (`shape`) and
their physical properties. Two optional tables let you accelerate individual bodies
(`accelerations`) or pull them towards specific positions (`targets`).

The [physics.rigid_bodies guide](../reference/nodes.md#physicsrigid_bodies) shows how
to build a pile of boxes with six nodes.

## The table of a group

Any table can place the bodies. Every column is optional, but the first row must name at least one:

| column | meaning | when the column is missing |
|---|---|---|
| `tx`, `ty`, `tz` | where the body starts, in metres; z is up | 0 |
| `rx`, `ry`, `rz` | how it is turned at the start, in degrees about x, then y, then z | 0 |
| `sx`, `sy`, `sz` | its size, times the model's | 1 |
| `vx`, `vy`, `vz` | its speed at the start, in metres per second (`mode` `dynamic` only) | 0 |
| `wx`, `wy`, `wz` | its spin at the start, in degrees per second about x, y and z (`mode` `dynamic` only) | 0 |

**Row k is body k.** Every row is a body, whatever its cells hold, and a row never moves up
into the place of another. A cell that is not a finite number counts as an empty one: 0, or 1
for a size. `physics.bodies` names the first such row in a warning. In a `driven` or `fixed`
group the body of such a row stays where it is until the row can be read again. The names in the
first row may be written in capitals.

A negative size mirrors the body along that axis, as it does in `geo.instance`. A size of 0
counts as 0.001.

The solver takes 4000 bodies at most, counted over all groups, and a group reads the first 4000
rows of its table. Bodies beyond the limit are left out, and the solver names the group they
belong to. They come in when another group makes room.

Bodies that overlap at the start are pushed apart in the first frames, and fast. Leave a gap
between them.

## Bodies that follow a table

Choose `mode` according to how you want the bodies to move.

- **`dynamic`.** The table sets the initial positions. The solver then calculates how
  the bodies fall and collide.
- **`driven`.** Each body follows its row on every frame. It can push dynamic bodies
  aside. Gravity and collisions have no effect on its own motion. Use this for a paddle
  controlled by an LFO or to let someone push boxes around with a tracked hand.
- **`fixed`.** Other bodies can land on these objects. If you edit the table, the
  objects move instantly to their new positions without pushing anything along the way.
  Use this for shelves, pegs or a funnel.

**Rows and bodies.** The solver identifies bodies by row number. Appending a row adds
a body. Removing a row removes the last body. Keep each object in the same row between
frames. Swapping two rows makes the corresponding bodies move to each other's positions.

**The columns.** `tx ty tz`, `rx ry rz` and `sx sy sz` count. A size that changes resizes the body
at once. A body that grows pushes its neighbours out and does not throw them. `vx vy vz` and
`wx wy wz` do nothing: the speed of a driven body is the way its row moved since the last frame.
`density` does nothing either.

**Jumps.** A row that moves a long way in one frame would throw everything in between. `jump` on
the solver sets the limit, 0.5 m at first. A body whose row moves farther is put there at once and
pushes nothing. Raise `jump` for a fast paddle. Lower it for a tracker that loses a blob and finds
it elsewhere. A row that turns its body by more than 90 degrees in one frame is a jump too, at
any `jump`. With `jump` at 0 a driven body never pushes, whether it moves or turns.

**Angles.** An angle may wrap: from 359 to 1 the body turns on by 2 degrees. It always takes the
shorter way round, so a body cannot be told to turn by more than half a turn in one frame.

**Fast and thin.** The solver looks where the bodies are once per step. A driven body that moves
farther than it is thick in one frame can pass a small body without touching it. Raise `substeps`,
or make the driven body thicker.

**Time.** While `speed` is 0, a driven body still goes where its row is, and pushes nothing. With
`speed` below 1 a driven body hits harder: it covers the same way in less of the bodies' time.

## A driven group from channels

`table.from_chan` turns channels into the table of a group. Channels with one value each give one
row: the channels `tx`, `ty` and `tz` place one body. A channel that is missing counts as 0.

A paddle that an LFO swings through the pile:

1. `chan.lfo` with `name` set to `tx`, `rate` 0.1 and `amplitude` 4: the paddle goes 4 m to each
   side, once in ten seconds.
2. `chan.constant` with `name0` set to `tz` and `value0` 0.4: the height of the paddle's middle.
3. `chan.merge`: the LFO into `in0`, the constant into `in1`.
4. `table.from_chan`: the merge into `in`. Its table has the columns `tx` and `tz` and one row.
5. `physics.bodies` with `mode` set to `driven`: the table into `table`, a `geo.primitive` box
   of 0.3 x 3 x 0.8 m into `model`.
6. That group into the next free `bodies` input of the solver.

## A tracker's blobs as a driven group

The library component [`blob_bodies`](../../library/README.md#blob_bodies) gives each blob of a
`tex.blob_track` a body. People or objects under a camera then push the other bodies.

1. Set up the tracker until its overlay marks what you want to follow. See
   [Tracking](../tracking.md).
2. Add `blob_bodies` from the `simulations` tab of the add dialog. Connect the tracker's `chans`
   to its `chans`.
3. Connect its `bodies` to the next free `bodies` input of the solver.
4. Measure what the tracker's picture covers in the room. Enter the metres in `room_width` (left
   to right) and `room_depth` (top to bottom).

**Place.** The middle of the picture lies at `center_x`, `center_y`. The top of the picture points
along +y. `height` is where the middle of each body is above z = 0. A negative `room_width`
mirrors the picture, a negative `room_depth` turns it upside down.

**Size.** `body_width` is how wide and deep each body is. At 0 each body is as large as its blob,
rounded to a centimetre. `body_height` at 0 makes a body as tall as it is wide. A body stands on
the floor if `height` is half of its height.

**Notes and other flat things: `body_width` 0.** A box takes the two sides and the angle of its
blob ([Angle and sides](../tracking.md#angle-and-sides)). An oblong, crooked note makes an oblong,
crooked box. Set `body_height` too: at 0 the box is as tall as a square of its area is wide.

**People on a floor: a set `body_width`, 0.5 for example.** Every person has an upright square
box of that width. A person's outline changes with every step, and so would its angle. For
upright squares as large as each blob, set `body_width` to 0 and turn `turned` off. Spheres
never turn.

**Look.** `shape` and `color` set how the bodies are drawn. With the alpha of `color` at 0 they are
invisible and still push. For a model of your own, connect the output `table` to a `physics.bodies`
with `mode` `driven`, in place of `bodies`.

**Blobs that come and go.** Each slot of the tracker has its own row, so a blob keeps its body when
another one leaves. A body that appears grows to its size within about half a second and pushes its
neighbours aside gently. A slot without a blob has a body too: 1 mm wide, 6 m above `height`, where
it touches nothing. Keep `jump` on the solver below 6, or bodies sweep down from there. A body that
hangs by a joint from a blob's body goes up with it and comes back with it.

**How many.** The tracker's `slots` decides, 4 at first. Two blobs that touch count as one for the
tracker, and their body stands between them.

**Two people who walk towards each other** squeeze what lies between their bodies. Neither
gives way, and a squeezed body can shoot off.

**What is inside.** Open the component to change it. From left to right:

- The upper rows take `x` and `y` of every slot from 0..1 to metres.
- The rows below work out `tz` from `id`: `height` for a slot with a blob, 6 m more for an empty one.
- The rows in the middle work out the width from `area` and `body_width`. A `chan.filter` makes it
  grow smoothly.
- The lowest rows stretch that width to the blob's two sides and work out `rz` from `angle`.
- `chan.rename` gives the channels their column names, such as `tx1` and `sx1`. `table.from_chan`
  with `layout` `numbered` turns them into one row per slot. The table goes into a `physics.bodies`
  with `mode` `driven`.

## A push per body

Wire a table into `accelerations`. Row 1 pushes the first body of the group's table, row 2 the
second, on every frame:

| column | meaning |
|---|---|
| `ax`, `ay`, `az` | the speed the body gains per second along x, y and z, in metres per second squared |
| `wax`, `way`, `waz` | the spin it gains per second about x, y and z, in degrees per second squared |

A change to this table never puts the bodies back to their start. Change it on every frame if
you like: make it from channels with `table.from_chan`.

The rows need not match the bodies. Bodies beyond the last row are not pushed. Rows beyond the
last body do nothing. A row with a cell that is not a number pushes nothing and keeps its place,
and the node says so in a warning.

A heavy body gains speed as fast as a light one, as with a `physics.field`. Only the bodies of a
`dynamic` group are pushed.

**Each body lifted by its own channel.** Channels named `az1`, `az2`, `az3`, each between 0 and
30, into a `table.from_chan` with `layout` set to `numbered`. Its table has the column `az` and
three rows. Wire it into `accelerations`: each channel lifts its body when it passes 9.81.

## Bodies pulled into a figure

Wire a table into `targets`, with the columns `tx ty tz` and one row per body. A spring pulls
each body to the place in its row. The bodies fly there, collide on their way and form the figure
the places draw: a ring, a grid, a word.

- **`pull`** switches the spring. At 1 the bodies are held at their targets. At 0 they are let go
  and fall. Bind it to a channel.
- **`stiffness`** is how hard the spring pulls. 40 brings a body home in about a second, 400 in a
  quarter of one.
- **`pull_damping`** is how much the spring brakes. At 1 a body arrives without swinging past.
  Below 1 it swings about its target first.

Increasing `pull` reduces gravity in proportion. At 1, gravity no longer pulls the bodies
below their targets, even with a soft spring. Collisions and fields can still displace
them. The springs then pull them back. Use `driven` if the bodies must follow the table
exactly.

When the targets change, bodies move towards the new targets from their current positions.
Only dynamic bodies with a valid target row respond. A missing row or a cell that isn't
a number disables the spring for that body. Springs control position only. The bodies
remain free to rotate.

**A figure that forms and falls apart.**

1. `table.text` with `format` `csv`: `tx,ty,tz` and one row per body, the places of the figure.
   Leave at least a body's width between two places.
2. That table into `targets` of the `physics.bodies`.
3. `chan.lfo` with `shape` `square`, `amplitude` 0.5, `offset` 0.5 and `rate` 0.1. Bind `pull`
   to it: five seconds the figure, five seconds the heap.

The shipped example `rigid-bodies` does this with rings of balls and boxes. Its bodies start on
the rings, so one table is both the start and the targets.

## Bodies that hang on each other

`physics.joint` ties the bodies of a group to each other, to bodies of another group or to a point
in the room: a chain, a pendulum, a puppet. It names a body by its row in this table, counted from
1. A `driven` group can hold dynamic bodies, such as a hand that leads a puppet. See
[physics.joint](../reference/nodes.md#physicsjoint).

## What a body collides as

`shape` on `physics.bodies` decides what the solver makes of the group's model:

- `hull`: the model with its dents filled in. A cup collides as a solid lump, and nothing falls
  into it.
- `box`: the box around the model. Boxes stack well and cost little.
- `sphere`: a ball as wide as the model's longest side. With a scale that differs per axis it stays
  a ball, as wide as the largest of the three.

A flat model, such as a plane, has no hull. It collides as the box around it, and `physics.bodies`
says so in a warning. So does a model made only of copies from `geo.tex_instance`: the bodies
then collide as a box of 1 m.

With `hull`, every size in the table needs a hull of its own. The group keeps the hulls of 64
sizes. A driven group whose bodies change their size on every frame builds hulls on every frame:
use `box` or `sphere` for it. A size that squeezes the hull flat makes that body collide as the
box around it.

A ball on the floor rolls on for ever, since nothing slows a rolling ball down. Set `damping` and
`spin_damping` on the solver, to 0.3 or so, and the balls come to rest.

## What a body is made of

Each group has its own `friction`, `bounce` and `density`. The solver has `friction` and `bounce`
for the floor and the obstacles.

- **`friction`:** where two things touch, the mean of their two values counts. Ice (0) on a floor
  of 0.5 slides with 0.25.
- **`bounce`:** the larger of the two values counts. A ball with `bounce` 0.8 bounces off a floor
  with `bounce` 0, and off every other body.
- **`density`:** how heavy a body is for its size. Only the ratio between groups shows. A body of
  density 10 pushes a body of density 1 aside. A body twice as large weighs eight times as much.
