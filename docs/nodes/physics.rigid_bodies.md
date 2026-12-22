## A pile of boxes in six nodes

1. Create a `table.text` node and set `format` to `csv`. Enter the following table.
   Each data row gives the starting position of a box in metres. The three boxes will
   fall from heights of 2 m, 3.5 m and 5 m.

   ```csv
   tx,ty,tz
   0,0,2
   0.2,0,3.5
   -0.1,0.1,5
   ```

2. Add `geo.primitive` and set `shape` to `box`.
3. Add `physics.bodies`. Connect the table to `table` and the box to `model`.
   The three boxes now form one group.
4. Connect the group to `bodies0` on `physics.rigid_bodies`.
5. Connect the solver's `out` to `geo` on `tex.render`.
6. Connect `view.camera` to `camera` on `tex.render`. Without a camera the render
   stays empty and displays a diagnostic.

The boxes fall onto the floor at z = 0 and come to rest. The solver simulates the floor
but leaves it invisible. Add a flat `geo.primitive` at z = 0 to make it visible.

You can skip step 2 if you want the default model, a 1 m cube.

## Several groups in one world

Every group needs its own `physics.bodies`. Wire each into the next free `bodies` input of the
solver: a new input appears when the last one is taken. Bodies of all groups collide with each
other, so balls roll off boxes and boxes pile up on balls.

A group has one model, one collision shape and one material. Balls and boxes are two groups.
So are wooden boxes and rubber boxes.

The solver's `out` draws every body as the model of its group, with the material that model
carries (`geo.assign_material` before `physics.bodies`). One wire into `tex.render` shows all
groups.

The shipped example `rigid-bodies` has balls and boxes as two groups, a driven paddle as a
third, a ramp as an obstacle and a `physics.field` to switch on.

## The groups

A `physics.bodies` is one group. Its page has the columns of the table, the modes (`dynamic`,
`driven`, `fixed`), the collision shapes, the materials, a push per body and the spring that
pulls bodies into a figure: [physics.bodies](../reference/nodes.md#physicsbodies).

## What starts a group over

A change to a group's table puts the bodies of that group back to their start. So does a change to
the form of its model, and to `shape`. The other groups go on from where they are. A group that
starts over can land inside bodies that have moved into its place. The solver pushes them apart.

This holds for a group whose `mode` is `dynamic`. A `driven` or `fixed` group follows its table
instead. A switch of `mode` puts the bodies of the group where the table has them. The tables on
`accelerations` and `targets` of a group never start it over.

`friction`, `bounce` and `density` of a group change while its bodies move. So does the material
of its model.

`reset` on the solver and the reset button of the solver put every group back to its start. A
restart of the app does not have to: see [After a restart](#after-a-restart).

## After a restart

The bodies go on from where they were when the project was closed. A heap lies as it lay, and a
chain swings on. Switch on **keep node state across restarts** in the Helpers window first: it is
off in a new project. See [State](../helpers.md#state). `persist` on the solver (under "more") is
on already. Switch it off for a solver whose bodies are to start from their tables each time.

**Who goes on.** Each group on its own: a dynamic group goes on if its table, the form of its
model, `shape` and `mode` are the same as when the project was closed. If you changed one of them
meanwhile, that group starts over. Everything else may change: the material, `gravity`, the
fields, the joints, the number of the `bodies` input. A table that is different at every start,
such as one with random places, starts its group over at every start.

**Driven and fixed groups** follow their tables, so they stand where the table has them now. The
show clock starts at zero, and a body moved by a `chan.lfo` may therefore stand elsewhere than
before. It pushes nothing on its way there. What hangs on it by a joint moves there with it.
Obstacles stand where their geometry is now, too. Bodies that overlap something at its new place
are pushed out of it.

**A heap at rest** stays exactly where it was if nothing around it changed. If something did, such
as an obstacle or a driven body at another place, the heap settles once more. The same happens the
first time something hits it after the restart. Most bodies then move by a few hundredths of their
size. Now and then some slip further, by about their own size.

**Late inputs.** The solver waits for a model or a table that is still loading. If the node on a
`bodies` input fails, the bodies of that group are kept until the node works again. If the input
shows another group at first, the old bodies are kept for 10 seconds.

`reset`, the reset button and **Start fresh** in the Helpers window put the bodies back to their
start. A body that the solver had dropped comes back where it was, at rest.

## The outputs

- **`out`** is geometry: every body where it is now. Wire it into `tex.render`, or into
  `geo.merge` together with the scenery.
- **`table`** has one row per body: `tx ty tz rx ry rz sx sy sz`, then `group`. `group` is the
  number of the input the body came in by, 0 for `bodies0`. The rows follow the inputs in order,
  and inside a group the rows of its table.

With one group, `table` goes straight into `geo.instance`. With several groups `geo.instance`
would draw one model for all of them: use `out` instead.

- **`mask`** is a picture: white where a body is, seen through the camera on `camera`.
- **`velocity`** is a picture of how fast each place of each body moves: red to the right in
  picture widths per second, green down in picture heights per second. A spinning body moves
  faster at its rim. Alpha is the mask.

Both pictures are for `tex.liquid` (`obstacles` and `obstacle_velocity`), and are made only
while something reads them. `width` and `height` under "pictures" set their size. Each body is
drawn as the outline of what it collides as: its box, ball or hull, seen flat through the camera.
The velocities come from the solver, so they hold for a body that turns or stops. They are exact
for an orthographic camera that looks along the `plane`'s normal. Wire the camera that the
`tex.render` of `out` uses, and the pictures line up with the drawing. Without a camera the
pictures stay empty, and the solver warns. See [tex.liquid](tex.liquid.md#rigid-bodies).

## Obstacles

Wire any geometry into `obstacles`: a model from `geo.file`, primitives placed by `geo.transform`,
several joined by `geo.merge`. Bodies collide with its triangles, so they fall into a bowl and roll
down a ramp. An obstacle is a thin shell with nothing inside. A fast or small body can pass through
it: raise `substeps`, or make the bodies larger or slower.

Obstacles may change while the bodies move, and bodies that rested on one fall on when it goes.

**Obstacles that move.** An obstacle that is moved or turned pushes the bodies in its way and
carries along those that lie on it. Put a `geo.transform` before `obstacles` and bind its
`translate` or `rotate` to a channel: a wall shoves a pile across the floor, a turning bar bats
balls away, a platform lifts what stands on it.

**What still jumps.** An obstacle whose size changes (`scale`, `uniform`) or whose mesh changes is
built anew where it is now. It pushes nothing, and it can leave bodies stuck inside itself. So
does an obstacle that moves farther than `jump` in one frame, 0.5 m at first. `jump` measures
the way of the obstacle's own origin. A turn counts on its own: an obstacle that turns by more
than 90 degrees in one frame jumps too, at any `jump`. A long bar that turns fast, but by less
than that, pushes with its full speed, and its ends can pass small bodies without touching them.
Raise `substeps` then. With `jump` at 0 no obstacle and no driven body pushes, whether it moves
or turns.

An obstacle may be flat: a `geo.transform` with a `scale` of 0 along one axis gives a sheet, and
the bodies land on it where it is drawn.

For moving things with a simple form, a `driven` group is the cheaper way: a box or a ball costs
less than a mesh.

Copies made by `geo.tex_instance` are no obstacles, since their places exist on the GPU only.

## Fields

Gravity pulls every body the same way. A `physics.field` adds a field of its own: a pull to a
point, a wind, a whirl, or a kick on a trigger. Wire it into a `field` input of the solver. Each
further field takes the next `field` input, 64 fields in all at most.

A field moves the dynamic bodies of every group. `strength` is the speed a body gains per second,
so a large or heavy body moves as readily as a small or light one. Driven and fixed bodies and
obstacles do not feel a field.

A point that pulls the pile to where an LFO puts it:

1. `physics.field` with `type` `point` and `strength` 12, into `field0` of the solver.
2. `chan.lfo` with `rate` 0.1 and `amplitude` 3. Bind the x of the field's `position` to it.
3. `damping` 0.5 on the solver, so the bodies settle around the point.

Set `strength` to -12 and the point throws the bodies apart.

The page of [physics.field](../reference/nodes.md#physicsfield) has the types, the kick and the
table that takes the place of the node.

## Joints

A `physics.joint` ties two bodies together or hangs a body from a point. Wire it into a `joint`
input of the solver. Each further joint takes the next `joint` input, and a table can hold a
joint per row, 4000 joints in all at most.

A pendulum in short: a `physics.joint` with `point` 0 0 3 and `anchor_b` 0 0 0.5 hangs the first body
of `bodies0` by its top, 3 m above the floor. With `connect` at `chain` one node ties a whole group
into a chain.

A change to a joint starts no group over. When a group starts over, its joints hold it again.

The page of [physics.joint](../reference/nodes.md#physicsjoint) has the types, the table, and
step by step a pendulum, a chain and a puppet.

## Bodies in one plane (2D)

`plane` holds every dynamic body in one plane: `xy` is level like a table top, `xz` and `yz` are
upright like a wall. A body in the plane cannot leave it and turns only about the plane's normal.
Gravity, fields, `accelerations`, `targets`, start speeds and pushes from other bodies move it
within the plane only. So do joints: they leave the depths of their bodies alone, and every hinge
turns about the plane's normal. Driven and fixed bodies, obstacles and the floor are not held.

**Depth.** Each body keeps the depth it starts at: its z for `xy`, its y for `xz`, its x for
`yz`. Bodies at different depths are layers that pass each other or touch at their rounded or
turned sides. Seen from the front they then seem to overlap. For a clean 2D picture, give all
bodies the same depth, the driven and fixed ones too.

A switch of `plane` acts at once and starts nothing over. Switched on, each body stays at its
depth of that moment and loses its speed and spin out of the plane. Switched off, the bodies are
free again.

## Balls that bounce off tracked blobs on a wall

Post-its on a wall, filmed by a camera, become boxes. Projected balls bounce off them.

1. The post-its: the library component `blob_bodies`, fed by the `chans` of the `tex.blob_track`.
   The page of [physics.bodies](../reference/nodes.md#physicsbodies) shows its set-up, under "A
   tracker's blobs as a driven group". Set `body_width` to 0 and `friction` to 0. Its bodies stand at
   z = 0.25, the component's `height`.
2. The balls: a dynamic group with `shape` `sphere`, `bounce` 1 and `friction` 0. Its table
   gives every ball the same `tz` as the post-its, and a start speed in `vx vy`.
3. The frame: a group with `mode` `fixed` and four long boxes around the picture's room, at the
   same `tz`. For the component's room of 4 m by 3 m, the table `tx,ty,tz,sx,sy` with the
   rows `0,1.6,0.25,4.4,0.2`, `0,-1.6,0.25,4.4,0.2`, `2.1,0,0.25,0.2,3.4` and
   `-2.1,0,0.25,0.2,3.4`.
4. The solver: `plane` `xy`, `gravity` 0 0 0, `floor` off, `bounce` 1, `damping` 0.
5. The camera: a `view.camera` at 0 0 8 with `target` 0 0 0 and `projection` `orthographic`. It sees
   the room as the tracker does, with +y at the top.

For balls that fall down the wall, set `gravity` to 0 -9.81 0.

With these settings a ball keeps its speed, slow balls included. Ball against ball, the balls
lose a little: about 2 % of their energy in a minute.

**Tracking position and size.** Each box follows its Post-it's position. The tracker
doesn't measure rotation, so the boxes stay aligned with the image axes even if you
turn the Post-its. With `body_width` at 0 each box has the area of its blob. The box is
always square, so an oblong note gets a square of the same area.

## Time

The bodies move one step per show frame, as long as something shows the node's result. `speed`
slows time down or holds it at 0. A frame that takes longer than a twentieth of a second counts as
a twentieth, so the bodies slow down instead of jumping.

While time stands (`speed` at 0, or a show clock on hold), driven bodies and obstacles still go
where they are put, and push nothing. A `kick` whose `trigger` rises in that time is lost. It is
not saved up for later.

The solver runs on one core of the CPU. A few hundred boxes cost little. Hulls of detailed models
and obstacles of many triangles cost more, and thousands of bodies in one pile can take longer
than a frame.

## Limits

- **Bodies:** 4000 in all groups together. The solver names the group whose last bodies it left
  out. They come in, each at its row, as soon as another group makes room.
- **Joints:** 4000 in all `joint` inputs together.
- **Sizes:** a body is at most 1000 times and at least a thousandth of its model's size. Nothing
  collides as smaller than 0.05 mm across or as larger than 2000 km.
- **Places:** at most 1 000 000 m from the origin along each axis. A number beyond counts as
  that.
- **Speeds:** no body moves faster than 400 m/s, or turns by more than an eighth of a turn in
  one solver step.

A number beyond these limits is brought within them. If a number in a body grows past what the
solver can hold all the same, the solver drops that body: it stays where it was and collides with
nothing. The solver's warning counts such bodies. `reset` brings them back.
