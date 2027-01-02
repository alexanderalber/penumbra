# Concepts

## How the network runs

**Cooking.** A node *cooks* when it computes its outputs. For example, a blur node
reads an image and produces a blurred copy. If the image and the blur settings stay
the same, penumbra can reuse that copy for every frame.

Each show frame has one *cook pass*. At 60 frames per second, penumbra has about
16.7 ms per frame. To work out which nodes need to run, it starts at the outputs
and works backwards through the network.

- Nodes with no output ports include projectors, recorders and senders such as
  `out.ndi` and `out.osc`. These nodes and the viewer determine which results the
  network needs. Visible thumbnails can request additional results if time permits.
- Before a node runs, penumbra computes any inputs it needs. For example, if a projector
  shows a blurred camera image, the camera node runs first, then the blur, then the
  projector.
- Most nodes can be skipped if nothing uses their output. The editor marks a node
  "not cooked" if it has no current result. [Some nodes](#inputs-and-nodes-that-cook-differently)
  run every frame even when you can't see their output.

**When a result changes.** A node normally needs to run again only if one of these
conditions applies.

- A parameter changed in the editor, through the control channel or through a binding.
- An upstream node produced a new result.
- The clock advanced and the node depends on time. Examples include video, animated
  noise and shaders that read `pn_time`. The [node reference](reference/nodes.md)
  identifies nodes that follow the clock.
- A background task finished, such as loading a file or decoding a video frame.

**Errors.** A node that fails displays an error and retains its last good result.
For example, a typo in a shader won't blank the projection during a show.

The [glossary](glossary.md) explains the terminology.
[ARCHITECTURE.md](../ARCHITECTURE.md#cooking) describes the implementation.

### Wires, bindings and node references

The editor distinguishes three ways to use data from another node.

| Connection | What it supplies | Appearance | Can it cross component boundaries? |
|---|---|---|---|
| **Wire** | The entire output, such as an image or a set of channels, to an input of the same kind | Solid line in the data kind's colour | Only through [ports](#components) |
| **[Binding](#bindings)** | A channel value or table cell that sets one parameter | Dashed line to the top of the node, green for channels | Yes |
| **[Node reference](#paths)** | A path to a node, as in the `node` parameter of `tex.select` | Dashed line | Yes |

In all three cases, penumbra evaluates the source first. A binding triggers a new
calculation only when the bound value changes.

### Inputs and nodes that cook differently

- **Feedback.** An ordinary loop would require a node to compute a result before its
  inputs were ready. The `previous` input on `tex.feedback` and `chan.feedback` uses
  the result from the previous frame, so you can close a loop there. The editor draws
  this wire as a dashed line. The source runs whenever the feedback node runs, even
  if nothing else displays the source. Use `repeat` on `tex.feedback` to run the loop
  [several times per frame](shaders.md#a-step-of-several-nodes).
- **Unused inputs.** `tex.switch` with `inactive: skip` and `tex.sequence` evaluate only
  the inputs they display. The same applies to `geo.merge` and `tex.composite` when
  you connect `show`. Channel k controls `in<k>`. A value of zero or less hides it.
  Nodes used only by hidden inputs pause. Feedback loops, caches and time machines
  resume where they stopped. Their thumbnails refresh at most once a second.
- **Input selection.** penumbra evaluates the `sequence` input of `tex.sequence` and
  the `show` input of `geo.merge` and `tex.composite` first. Their values determine
  which other inputs the node needs.
- **Every frame (eager).** `chan.clock`, `chan.sequence`, `chan.count` and `chan.tap_tempo` run
  on every pass. A clock can therefore detect changes to `run` even while its scene is hidden,
  and a count or a tempo misses no press. The nodes they're wired to run as well.
  The reference marks these nodes "Cooks in every frame".
- **On demand (lazy).** Some nodes produce extra outputs only when you connect them,
  view them or refer to them from another node. Examples include `meters` on
  `chan.beat_analysis`, `audio` on `tex.ndi_in` and `velocity` on `tex.fluid`.

### Time

- **The show clock** counts frames at 60 a second and starts at 0 when a project opens. Every
  node that follows the clock reads the same time in a pass. It is paced by a projector's
  display, or by a timer when no output runs (see [Helpers](helpers.md#outputs)).
- **Late frames are skipped.** When a pass takes longer than a frame, the clock jumps ahead to
  where it should be. Animations stay in step with the wall clock and with the music.
- **Pause** (the status bar, or `cook.play`) stops the clock. Everything that follows it stands
  still. Edits, cameras and incoming OSC still show.
- **Cues and restarts.** A `chan.sequence` whose steps `hold` is a cue list: its `go` moves
  it to the next cue (see [Shows](#shows)). A piece or a clip starts over
  when a channel turns on: a `chan.clock`'s or `chan.sequence`'s `run`, a `tex.video_file`'s
  `restart`. Bind that channel to a key, an OSC message or a show step (see [A clock per
  piece](#a-clock-per-piece), [Shows](#shows), [Video clips on cue](#video-clips-on-cue)).
  Feedback loops, caches and other nodes that keep state start over with R, the reset button
  or `node.reset`.

## Nodes, families and data kinds

Each node in a project has a type written as `family.name`. For example, `tex.noise`
belongs to the `tex` family and `chan.lfo` belongs to `chan`. The node's header colour
identifies its family. A wire's colour tells you what kind of data it carries.
You can connect an output only to an input of the same data kind.

| Data kind | Wire colour | Contents | Example source families |
|---|---|---|---|
| `tex` | purple | 2D pictures on the GPU, linear light, premultiplied alpha, values above 1 allowed | `tex` |
| `chan` | green | named channels of numbers; the last sample is the value now | `chan`, `script` |
| `audio` | cyan | sound: a gapless stream of sample blocks at a sample rate | `audio`, `tex` (`ndi_in`) |
| `table` | blue | rows of text cells | `table`, `script`, `physics` |
| `geo` | orange | meshes with parts, materials and transforms | `geo`, `physics` |
| `mat` | pink | a material | `mat` |
| `light` | yellow | one or more lights | `light` |
| `view` | silver | one camera | `view` |
| `vol` | grey-blue | a 3D grid of cells on the GPU | `vol` |
| `pts` | mint | points on the GPU: a list of attributes (position, colour, scale, ...) with a value per point | `pts` |
| `bodies` | coral | a group of rigid bodies with initial positions, models, collision shapes and material properties | `physics` |

**Adding inputs.** `tex.composite`, `tex.switch`, `tex.sequence`, `chan.merge`, `chan.switch`,
`geo.merge` and `light.merge` accept up to 64 inputs of the same kind. The editor
numbers them from zero (`in0`, `in1`, ...). Connect the spare input at the bottom to
reveal another. Disconnecting an input in the middle leaves a gap so that layer order
and switch indices stay the same. Omit `input` in `node.connect` to use the next free input.

**Images (`tex`).** Start with noise, a solid colour, text, an image, a video or a PSD
layer. You can adjust levels, blur or transform the image, combine layers and write
custom shaders. Use `tex.mapper` for projection mapping and `tex.render` for 3D scenes.

- `tex.bloom` makes lamps, neon and bright text glow.
- `tex.blur` takes a `map` that says how far each part is blurred. For depth of field, make the
  map from the distance in alpha of `tex.render`'s `data` output.
- `tex.math` calculates every pixel with an expression you type. `abs(in0.rgb - in1.rgb)` is the
  difference of two pictures, `in0.rgb * (1.0 - smoothstep(0.3, 0.8, length(uv - 0.5)))` a vignette.

**Channels (`chan`).** Generate signals with `lfo`, `noise` or `constant`, process them with
`math` and `filter`, or exchange values over OSC. Use [bindings](#bindings) to control
parameters. `trail` stores recent samples for plotting or further processing. It starts
empty and fills as samples arrive. `range` brings values into the range a parameter needs,
`count` counts presses, `switch` chooses between sets of channels, `analyze` gives the sum
or the largest of many values and `delay` plays channels back later.

- `tex.from_chan` converts channels into an image with one row per channel and one
  pixel per sample. A shader can then look up values in the image. Channels named `r`,
  `g`, `b` and optionally `a` can also reconstruct a colour from `chan.from_tex`.
- `chan.from_tex` measures an image or selected regions. It can return the mean,
  sum, minimum, maximum or fraction of pixels above a threshold. A 1 x 1 mean gives
  the average colour. Summing a binary mask counts the pixels set to 1 exactly.
  To read individual pixels of a small image, set `layout` to `texels` and use `names`
  to name the channels. See [`chan.from_tex`](reference/nodes.md#chanfrom_tex).

**Sound (`audio`).** Capture a device, play a file, generate a test tone, mix sources
or play instruments and drones. `chan.beat_analysis` converts sound into control
channels. See [Audio](audio.md).

**Tables (`table`).** Enter text directly or use `table.file` to read CSV, TSV or plain
text. The node reloads the file when it changes. `table.web` reads JSON, CSV or text from a
web address ([Data from the web](web-data.md)). Tables can supply data to scripts and OSC.

- `chan.from_table` converts each column or row into a channel named after its first cell.
  A bound parameter follows the last numeric value in the column or row.
- `table.from_chan` converts channel values into cells. For example, an oscillator
  or tracker can supply positions to `physics.bodies`.
- `out.table` writes CSV or TSV. Leave `file` empty to use `export/<node name>.csv` in
  the project folder. Mode `changes` writes whenever the table differs from the file.
  Mode `manual` waits for `table_out.write`. Enable `overwrite` to keep a single file
  for another program to read. Otherwise each new file gets a suffix such as `_2` or `_3`.

**Points (`pts`).** Each point on the GPU has a `position` and can have attributes such
as `normal`, `color`, `scale` and `uv`. TouchDesigner names also work. For example, `P`
means `position` and `Color` means `color`.

Use `pts.generate` to place points on a shape or `pts.particles` to simulate moving
particles with a finite lifetime. Modify or connect points with `pts.noise`, `pts.math`,
`pts.trail` and `pts.proximity`. Use `geo.from_pts` with `tex.render` to draw sprites,
instances of a model or lines. [Points](points.md) covers conversions between points,
images, geometry, channels, tables and files, and compares these nodes to TouchDesigner's POPs.

**Volumes (`vol`).** `vol.smoke` simulates smoke in a box. Without an emitter the box
stays empty. Hot smoke rises against `gravity`, swirls and fades. When fuel gets hot
enough it burns, producing heat and more smoke. The gas expands, widening the jet.

- Connect up to 64 emitters to `vol.smoke`. Each `vol.emitter` supplies one emitter.
  Alternatively, supply a table with `x` and `y` columns and one row per emitter.
  Updating the table lets you move emitters or change their number. Emitters act in
  order, so each affects the result of the preceding ones.
- Connect `vol.obstacle` to an `obstacle` input to place a stationary sphere or box
  in the flow. State snapshots include the smoke.
- `tex.render_volume` renders the entire box from the front. Use `glow` and an image
  on `palette` to colour the hottest parts. For dense, burning smoke, reduce `thickness`
  well below 1 to see inside. The `density` output gives a greyscale image of smoke
  coverage that you can recolour with `tex.lookup`.

Where parameters have the same meaning as in NVIDIA Flow, they use its names and
defaults. The strength of each effect was matched by eye against one Flow scene.

**Rigid bodies (`physics`).** [`physics.bodies`](nodes/physics.bodies.md) defines a
group of bodies. A table gives the position of each body and a model determines its
appearance. The collision shape (`hull`, `box` or `sphere`) can differ from the visible
model. Set `friction`, `bounce` and `density` to control the material.

- In `dynamic` mode, the solver moves the bodies. In `driven` mode, the table sets
  their positions every frame. For example, a tracked hand can push other bodies
  aside. In `fixed` mode the bodies stay put.
- For dynamic bodies, the `accelerations` table applies a separate acceleration to
  each body. The `targets` table uses springs to pull bodies into a pattern.
  Set `pull` to zero to release them.
- Connect one group to each `bodies` input on [`physics.rigid_bodies`](nodes/physics.rigid_bodies.md).
  Dynamic bodies fall under `gravity` and collide with each other, the floor and
  geometry connected to `obstacles`. Changing a dynamic group's table or shape resets
  just that group.
- Connect `physics.field` to a `field` input to attract bodies to a point, apply wind,
  create a vortex or trigger an impulse. The field affects dynamic bodies in every
  group. You can control its parameters with channels.
- Connect [`physics.joint`](nodes/physics.joint.md) to a `joint` input to tie bodies together
  or hang them from a point. One node can make a pendulum or a whole chain. A table of joints
  makes a puppet.

The solver's `out` supplies geometry to `tex.render`, with each model at its current
position. Its `table` output includes group numbers and the columns `geo.instance`
expects. The [rigid-bodies example](../examples/rigid-bodies/README.md) combines two
groups, a driven paddle, an obstacle, a field and springs.

**3D scenes (`geo`, `mat`, `light` and `view`).** Import geometry or create primitives,
then transform and merge them. Apply materials with `geo.assign_material`. Connect
the geometry, lights and a `view.camera` to `tex.render`. Rendering requires a camera,
which can use perspective, orthographic or calibrated projection. Coordinates are in
metres with the z axis pointing up. To preview a mapping, use `light.projector` to
project an image through a virtual camera onto a model of the room. To show one scene on several
screens in a room, use a [`view.screen_mapper`](mapping-without-camera.md#screens-in-a-room-a-window-for-each)
for each screen in place of `view.camera`.

- **Import.** `geo.file` reads OBJ, STL, glTF and FBX. FBX works from file version 7.0 on, binary or
  ASCII. Binary is the default of Blender, Maya, 3ds Max and Unity. An FBX 6 file gives an
  error: export it again as FBX 2011 or later. Each FBX model becomes a part with its name,
  placed as in the file, in metres and z up. Materials bring their diffuse colour and texture,
  embedded or from a file beside the FBX.
- **Animation.** Each part follows the animation stored in the file. For skinned models,
  linear blend skinning combines the effects of each bone using the vertex weights.
  Pick an animation with `take` from the list in `takes`. The `play`, `speed` and `loop`
  controls work as for video. With `play` off, bind a channel to `time` to control
  playback. Posing runs on the CPU and costs about 20 ns per vertex per frame.
  If a file requests dual quaternion skinning, penumbra warns and uses linear blending.
  Twisted joints may look thinner. The importer skips blend shapes, cameras and lights.
- **Parts of a model.** The parts of a file have names, and the `parts` output of `geo.file` lists
  them. Three nodes take a pattern of names in `parts`. `geo.assign_material` with `window*` lets
  only the windows of a house glow. `geo.transform` with `door` moves the door. `geo.delete` with
  `roof` hides the roof, and with `^window*` it leaves nothing but the windows. Separate several
  names with spaces. `*` matches any run of characters. `^` leaves a part out. For a name with a
  space in it, write `*` in its place: `Front*Door`. The nodes work in a row, and a part keeps its
  name and id in all of them.
  A picked part turns and scales about the middle of its own box. In an animated file that is the
  box of the current frame. To swing a door on its hinge, use two `geo.transform` nodes with the
  same `parts`. The first has `order` on `str`, half the door's width in `translate` and the angle
  in `rotate`. The second moves the door back by the same half width.
  An STL file and a `geo.primitive` are one part. Copies from `geo.tex_instance` and `geo.from_pts`
  share their parts: move a part before the node that makes the copies.
  A height map keeps the edge between two parts closed where one material covers both. With the map
  on one of them only, a gap can open there.
- **Shapes.** `geo.primitive` makes a box, sphere, plane, cylinder, cone, torus or disc, each
  with texture coordinates.
- **Height maps.** A picture gives a surface a relief. Wire it into `height_map` of `mat.pbr`,
  `mat.phong` or `mat.constant` and set `height`: white stands out that far, black stays.
  Outlines, shadows and the render's `data` output follow, and a video moves the surface.
  The model needs texture coordinates. A plane of two triangles is enough: the render splits a
  copy of the model into up to 262,144 triangles by itself, and shows only light and shade until
  that copy is ready. Many copies of a model share that number, so each gets a coarser relief.
  With more than 2,048 copies in one render the surfaces stay in place and only light and shade
  change. An animated file gets light and shade only as well.
  `height_base` picks the brightness that stays on the surface. `relief` on `shading` keeps the
  surface in place, for projection onto a real object. Two things to know about shapes: where the
  left and right edge of the picture meet on a sphere, a picture that does not tile leaves a step,
  and on a box a surface that goes in far (`height` below 0) sticks out past its neighbours at the
  edges. Other nodes, such as `out.mesh` and `pts.from_geo`, get the model without the relief.
- **Other maps.** `mat.pbr` and `mat.phong` take pictures for more than colour, as texture sites
  offer them. `normal_map` adds fine bumps for the light. `occlusion_map` darkens joints under
  `light.ambient` and `light.environment`. `emit_map` glows in the picture's colours. `mat.pbr` also
  has `roughness_map` and `metallic_map`. A wired map replaces the param of the same name.
  Occlusion reads red, roughness green and metallic blue. A grey picture works in each, and one
  packed glTF picture can go into all three. Load the files with `tex.image_file` as they are.
  If the bumps of a normal map look lit from below, set `normal_y` to `down`.
  The [materials example](../examples/materials/README.md) uses each of these maps.
- **Glow.** `blend` on `add` makes a surface pure light: its colour is added to what lies behind
  it. Use it for holograms and light beams. Surfaces in front still hide it. It casts no shadow
  and is missing from the `data` output. A closed model such as a sphere also shows its far side.
  `mat.constant`, `mat.phong`, `mat.pbr` and `mat.wireframe` have it. For points, use `blend` on
  `geo.from_pts`.
- **A picture for each copy.** Set `sheet_columns` and `sheet_rows` on `mat.constant`, `mat.phong`,
  `mat.pbr` or `mat.shader`, and the picture counts as a sheet of that many tiles. Each copy shows
  one of them, and a single model shows the first. A video works as well. All maps of the material
  are cut the same way: a sheet of normal maps needs its tiles in the same places. Texture
  coordinates outside 0 to 1 repeat the tile. Tiles whose sides are powers of two, such as 256 x 256,
  stay cleanest at their edges when they are small on screen.
  Three nodes make copies, and each can say what a copy shows: which `tile`, its `opacity` and its
  `glow`, the factor for the material's `emit`. `geo.from_pts` reads them as
  [attributes of the points](points.md#a-picture-for-each-point), `geo.instance` as columns of its
  table, `geo.tex_instance` from the red of three pictures. Without a `tile` the copies take one
  after the other. See-through copies of `geo.instance` are drawn from far to near. Those of the
  other two nodes are not sorted, so a far one can cover a near one. `blend` on `add` avoids that.
  `out.mesh` writes neither tiles nor opacity.
- **More triangles.** `pn_vertex` in a `mat.shader` can only move the vertices a model has, and a
  box has 24. A height map does not need this node.
  `geo.subdivide` splits the triangles and keeps the shape. `levels` halves every edge that
  many times. `max_edge` leaves edges alone that are short enough already, measured with the
  size the model has at this node. Set `normals` to `smooth` to keep hard edges closed when the
  surface moves. The split runs on the CPU, once for each change of the model. A model that is
  animated from a file is split again for every pose and shows a little late when that takes
  longer than a frame. All models at one node may have 4 Mi triangles together after the split.
- **Export.** `out.mesh` writes OBJ, STL or GLB with each model in its scene position.
  OBJ stores parts as objects and glTF stores them as nodes. Only GLB retains material
  colours. No format exports textures. File naming, `overwrite` and the `changes` and
  `manual` modes work as for `out.table`. Use `mesh_out.write` for manual export.
- **Instances.** With `instances` set to `expand`, penumbra reads `geo.tex_instance`
  copies back from the GPU and writes them individually. Use `manual` for animated
  instances or `changes` will write a file every frame. With `skip`, each model is
  written once without copies. If the file would exceed 4 Mi triangles or 256 MiB,
  the node reports an error and writes nothing.

**Scripts (`script`).** [Python scripts](scripts.md) can read channels, tables and
images and return channels, a table, an image and a mesh.

**Outputs (`out`).** These nodes send data to devices, files and other applications.
For example, `out.projector` displays an image full screen or, with `window` enabled,
in a desktop window.

**Components (`comp`).** A [component](#components) contains a network of its own.

The [node reference](reference/nodes.md) lists all types and parameters.
[How the network runs](#how-the-network-runs) explains when each node runs.

## Params

A parameter (often shortened to *param*) is a setting on a node. It can hold a number,
vector, colour, choice, text, file path or [palette](#palettes).

**Entering values.** Drag a slider or type a number in the adjacent field. A *soft*
range limits the slider, so you can type a value beyond its limits. A *hard* range
also limits typed values. Colours use linear light and can exceed 1. File paths are
relative to the project directory. When a file changes, penumbra reloads it.

**Finding a setting.** Expand a section such as `occlusion` on a render node or `warp`
on a mapper. The section stays open for all nodes of that type. Less common settings
appear under "more" at the end of the panel. A shader header or a script's `PARAMS`
can add rows under "from the shader" or "from the script".

**Getting help.** Hover over a name for a short explanation. Click the circled "i" for
the type, default, range, units, meaning of each choice and whether a channel can
control the setting. Click elsewhere or press Escape to close the help. Use
`node.kinds {kind, param}` to read the same information over the control channel.

**Greyed-out settings.** A grey parameter has no effect with the current settings or
connections. For example, `key` has no effect on `audio.instrument` with the `kick`
preset. You can still set it in advance. Hover over the name for the reason or check
`applies: false` in `node.info`. Grey italics mean the setting is also locked.
For example, camera calibration overrides `fov` until you clear `calibration`.

**Reverting a change.** A reset button appears when a value differs from its default.
Dragging a slider counts as one undo step, however long the drag takes.

**Older projects.** If the project contains a parameter the node no longer supports,
the project still loads. The node displays a warning and a button to remove the obsolete
value.

## Palettes

A palette lets you change several colours at once by choosing a name. Use `tex.ramp`
to make a gradient or `tex.lookup` to recolour an image. The library components `breathe`
and `pulse` also accept palettes. In a [shader](shaders.md#params), declare a palette
with `// @param look palette = blood`.

For a colour look made in a grading program, set `file` of `tex.lookup` to its `.cube` file.
It changes every colour of a picture, and takes the place of the palette.

- **Palettes** are a handful of colours meant one by one (a colour per face): `sea`, `blood`,
  `candy`, `pumpkin`, `ember`, `neon`, `pastel`, `forest`, `primaries`,
  `mono`. **Colormaps** are ramps meant to be blended along: `grey`, `fire`, `ice`, `viridis`,
  `magma`, `inferno`, `plasma`, `cividis` and `twilight` (the last five from matplotlib).
  Either works anywhere; a node decides whether it takes the colours one by one or blends.
- **Your own:** type hex colours straight into the param, as colorhunt or coolors give them:
  `31aaa9 f8e0a4 a82020 6c1a1a`, `#31aaa9, #f8e0a4`, `31aaa9-f8e0a4-a82020`, a pasted
  colorhunt or coolors URL, or the digits run together. 6 digits per colour (sRGB, as every
  colour picker shows them), 8 with alpha, up to 32 colours. To give one a name, put it in
  `palettes.txt` in the project directory, one per line:

  ```
  # my palettes
  dusk: 2c3e50 fd746c ff8c52
  moss = #1b4332 #52b788
  ```

  or use `palette.set {name, colours}` (`palette.remove {name}` takes one away). Every node
  naming a palette picks up an edit of the file at once. A line that does not parse, a name
  given twice or a built-in name is skipped with a warning on the nodes that read the file.
- **In the param panel** the row shows the colours, the name or hex list as text, and a menu
  (`...`) with every palette and its colours.
- **From a channel:** bind the param like a number. The channel's value picks a palette by
  its place in the list `palette.list` returns (the built-in set in the order above, then
  the project's own), rounded and wrapping around: a counter or a MIDI knob steps through
  them, a `chan.sequence` step can switch the look of a piece.
- **Empty** means no palette; what that does is the node's: `tex.ramp` uses its `keys`,
  `tex.lookup` its `lut` input, `breathe` and `pulse` their colour params.

## Bindings

To control a parameter with a channel, drag a wire from a `chan` output onto the
parameter row. For a vector or colour, drop the wire onto the individual field you
want to control. You can also click the link button at the end of the row and choose
a channel by name.

**Reading a binding.** The row shows the source and its live value. The parameter name
takes the channel colour. Integer parameters round to the nearest integer. A boolean
switches on at 0.5. Hard ranges limit the result. Removing the binding restores the
stored value. If the channel disappears, penumbra temporarily uses the stored value
and displays a warning.

**Tracing a binding.** A dashed line runs to the top of the destination node. Channel
bindings are green. To reduce clutter, right-click the editor and clear "All binding
lines". Each binding then appears as a short stub until you select or hover over either
end of the connection.

**Feedback.** Suppose you want a simulation to restart when a measurement of its own
output indicates that all activity has stopped. Binding `reset` directly to the measurement creates a circular
dependency. The error might read `binding /loop.reset to /alive would make a loop`.

Insert `chan.feedback` to delay the measurement by one frame. Connect the measurement
to `previous` and bind `reset` to the feedback node's output. See the
[`chan.from_tex` example](reference/nodes.md#chanfrom_tex).

### Text and choices

Text params and choices bind too, so a table or a `script.python` can change them during a
show. The link button lists the chan nodes and the table nodes; a table offers its rows and
then its cells. Dropping a chan wire on the row binds the whole param.

- **A table cell** is one cell of the source's first `table` output. Rows and columns count
  from 0, or go by header: a row by its first cell, a column by its cell in the first row.
  A text param takes the cell as it is. A number param reads it as a number. A choice takes
  the entry with that name, case and surrounding spaces aside.
- **A channel into a text** is written by a format: the placeholder `{}` stands for the
  number. `{}` gives up to three digits after the point and drops trailing zeros (`3`,
  `0.5`). `{.2}` gives exactly two, `{.0}` none. Text around it stays: `{.1} m`,
  `Round {}`, `{.0}%`. Write `{{` and `}}` for a brace. Without a format the binding uses
  `{}`.
- **A row per cue.** A cell binding names a fixed cell. For a value that changes with the cue,
  bind the `row` of a `chan.from_table` to a `chan.sequence`'s `step`: its channels then hold
  that row's numbers, which a format turns into text.
- **A row per entry of a choice.** Bind the `key` of a `chan.from_table` to the choice, for
  example `parent.look`. Its channels then hold the numbers of the row whose first cell is the
  entry's name, in the same frame. A param that only takes a number, such as `iterations`,
  binds to one of those channels. Lines to copy are on the
  [chan.from_table](reference/nodes.md#chanfrom_table) page.
- **A channel into a choice** picks the entry by its place: 0 is the first, rounded, held at
  the first and the last.
- **A `chan.dropdown` into a text or a choice** gives the name of its entry. A choice takes its
  own entry of that name, wherever that entry stands in its list. So one dropdown can drive the
  same choice in several nodes, shader params included, and the lists need not share an order.
  A number param bound to the dropdown gets the entry's place, 0 for the first. To pick a
  choice by place instead, name the channel: `node.bind {param, from, channel: "value"}`.
- **A text a choice does not have** leaves the choice at its last entry, and the node shows a
  warning that names the text.

File paths, node references and scripts cannot be bound. From the control channel:
`node.bind {param, from, cell: {row, col}}` for a cell and
`node.bind {param, from, format: "{.1} m"}` for a formatted channel. In `project.ron` such a
binding is written as `(node: "scores", cell: (row: 1, col: "name"))` or
`(node: "lfo1", format: "{.1} m")`. A plain channel binding keeps the short form `"lfo1:x"`. A
follower is written `"parent.preset"`, by command `node.bind {param: "/rd/step.preset", from:
"parent.preset"}`.

### Following a component's param

A param can follow a param that a component declares with an `@param` line. The follower takes
the value whole, in the same frame:

- **Numbers:** a bool, int or float goes into a bool, int or float. Ints round, a bool counts 0
  or 1. One field of a vector or colour takes a number too.
- **Vectors and colours** go whole into a vector of as many numbers. A colour takes a colour or
  three or four numbers.
- **Choices** go by name, so the two lists need not share an order. A name the follower lacks
  leaves it at its last entry, with a warning. A number picks the entry by place.
- **Text** takes a choice's name or a text, and writes a number with `{}`.

Other pairs are refused when you bind. In `project.ron` and by command the source is
`parent.preset` for the node's own component, or a path such as `/rd.preset` for another one.
`parent` reaches one level up: a component inside a component passes a value down by declaring
a param of its own that follows `parent.preset`. An `@expose` param cannot be followed; bind to
the inner param it shows instead.

- **Saved to the library, copied, renamed:** `parent` names whatever component the node sits in,
  so every copy follows its own.
- **Pasted into another component:** the node follows that component's param of the same name.
  When there is none, the paste leaves the binding out and says so.
- **Grouped (Ctrl+G):** the nodes go on following the old component, written as `/rd.preset`.
- **Dissolved:** each follower keeps the value it had. When the component's param was bound,
  the follower takes over that binding.
- **A param the component does not declare:** a command is refused and lists the component's
  params. A file still loads: the follower keeps its own value and warns, for example
  "follows parent.preset, but /rd has no param `preset`".

### Buttons, sliders and dropdowns on the node

`chan.button`, `chan.slider` and `chan.dropdown` are steered right on their node in the network
editor, without selecting it. **Button:** with `mode` `momentary` its channel is 1 while the mouse button is held
on it; with `mode` `toggle` each click switches it between 1 and 0. **Slider:** dragging on it
sets `value` between `min` and `max`. With Shift held, the slider moves a tenth of the mouse's
way, for fine steps; pressing or letting go of Shift mid-drag does not make it jump. One drag
is one undo step. **Dropdown:** a click opens the list of its `entries`, and picking one sets
`value` to that entry's name. One pick is one undo step. `entries` holds one entry per line.
The line above the control shows the channel's value: `1` or `0` for a
button, three decimals for a slider, the entry's place for a dropdown (0 for the first). A
toggle's state, a slider's value and a dropdown's `value` are params, saved with the project. A momentary press is no edit: it leaves no history
and works while Claude edits. A press shorter than a frame still shows for one frame. Presses that
follow each other faster than the frames come out one after the other, with a frame at 0 between
them. This also holds for keys, MIDI notes and the 3D mouse's buttons. Bind params to their channel like to any other. From the control
channel: `chan.press {path}` (or `{path, down}` to hold and let go) presses a button,
`node.set` moves a slider. `chan.pick {path, entry}` picks a dropdown's entry by its name
(`"maze"`) or its place (`2`); `node.set` on `value` picks by name too. A `value` that names
no entry leaves the dropdown at the entry it gave last, and the node shows a warning.
With `show` ticked, the control also appears on the show screen while
[show mode](getting-started.md#show-mode) is on. There it still works, but a change makes no
undo step and is saved only after show mode ends. A crash restart in show mode keeps it.

`chan.tap_tempo` has two momentary buttons on its node, `tap` and `1`. See
[Tempo by hand](audio.md#tempo-by-hand).

### Keys

`chan.keyboard_in` turns keys into channels: with `keys` at `1 2 3 4` (the default) it has
`key_1` to `key_4`, each 1 while its key is held, and `last`, the index in `keys` (from 0) of
the key pressed last, which stays until another listed key is pressed and starts at 0 when the
project opens. Bind a switch's `index` (or a `chan.constant` that several switches follow) to
`last`, and the number keys switch the show's pieces. Keys count only while a penumbra
window has the focus: the editor, the viewer's own window or a projector output (click it
once). A key typed into a text field and a key held with Ctrl, Alt or the Windows key do not
count. The number pad's digits are the digits; letters are named as the keyboard layout labels
them. **learn from OSC** in a param's link menu also takes a key a `chan.keyboard_in` lists,
and binds its gate. From the control channel: `keyboard.press {key}` (or `{key, down}` to hold
and let go) and `keyboard.status`.

One key can also go through all the pieces. Wire a `chan.keyboard_in` with that one key in `keys`
into a `chan.count`, set `limit` to `loop` and `max` to the number of the switch's last input, and
bind `index` to the count's `key_1`.

### Mouse and 3D mouse

`chan.mouse_in` turns the mouse pointer into channels, wherever it is on the desktop, inside
penumbra or not: `x` and `y` are shares of a display, 0 to 1 from its bottom left (`y` is 1 at
the top); `inside` is 1
while the pointer is on that display; `left`, `right` and `middle` are 1 while held. Its
`display` names the display as an output's `display` does (or `\\.\DISPLAY2`); empty, it
is the display the pointer is on. On a named display `x` and `y` keep following the pointer
past 0 and 1 when it leaves. Name a projector's display, and the pointer over the projection
is a position in the projector's picture. `wheel` sums the notches turned anywhere (up
positive); headless runs have no wheel. The node reads the pointer once a frame, so a click shorter than
a frame can be missed. From the control channel: `mouse.status` (pointer, displays, wheel) and
`mouse.fake {x, y, buttons?}` (desktop pixels; `{real: true}` ends it; `{wheel}` turns the
wheel).

`chan.spacemouse_in` turns the 3D mouse (see [navigation](navigation.md)) into channels, each
-1 to 1: `right`, `up`, `forward` (slide, lift, push the cap away), `pitch`, `yaw`, `roll`
(tilt it nose up, twist it clockwise, tilt it to the right), `button_left` and `button_right`
(1 while held), `connected`. A viewer flying a free view and the node both follow the cap at
the same time. **learn from OSC** also takes the 3D mouse while such a node exists: press a
button, or push the cap clearly along one axis.

### MIDI controllers

`chan.midi_in` turns a MIDI controller into channels. Its `device` is a part of the device's
name, such as `easy control`; the … menu beside it lists the devices. Empty, it reads every
MIDI input. Each control you move becomes a channel, named after its MIDI channel (1 to 16)
and number:

- `cc_1_24`: control change 24 on channel 1, a fader, knob or button, 0 to 1.
- `note_1_36`: a key or pad, 1 while held. A tap shorter than a frame still shows for one
  frame. `note_1_36_vel` holds how hard it was hit, 0 to 1, and keeps it after the release.
- `bend_1` (-1 to 1), `pressure_1` (0 to 1), `program_1` (the number, 0 to 127).

A control appears only after it has moved once. **learn from OSC** in a param's link menu
takes MIDI too: move a fader, and the param is bound to it. A pad binds its `note_` channel.
The channels hold their last value when the device is unplugged. penumbra looks for the
device every second, so a device plugged in again goes on by itself. Windows may give it another
name then (`Pad 2` for `Pad 1`). A `device` that is part of both names finds it again, and each
control takes over as soon as you move it. Many controllers send
7-bit steps, which can show on a slow fade; a `chan.filter` after the node smooths them.
`pairs` reads 14-bit controls (control changes 32 to 63 refining 0 to 31). Leave it off for a
controller that uses 32 to 63 as controls of their own, as most do.

MIDI clock from a drum machine or another program becomes a tempo on the same node, with the
channels `chan.beat_analysis` has: `bpm`, `beat` (0 at a beat, rising to 1), `tick` (1 for a
frame on each beat), `bar`, `bar_beat`. `beats` counts beats since the start, `playing` is 1
between start and stop, `clock` is 1 while clocks arrive. Bind to these instead of the audio
analysis, and the show follows the device's tempo exactly.

`out.midi` sends its input's channels to a device, named as `chan.midi_in` names them:
`cc_1_24` sends control change 24, `note_1_36` a note on while above 0 (its value the
velocity, or the value of `note_1_36_vel` when that channel comes too) and a note off at 0. Without a MIDI channel in the name (`cc_24`, `note_36`) the
node's `channel` is used. This lights pads and moves motor faders on controllers that take it,
or drives another program. It sends only what changed, and everything again when the device
is opened anew. A note that is on goes off when its channel disappears from the input or the wire
is pulled. When another `out.midi` holds the same note on that device, the note stays on until
both have let go. Faders and the other controls stay where they were. If sending fails, penumbra opens
the device again within a second. Every note that was on goes off then, and the notes that
should be on are sent again.

**Sending the tempo.** Tick `clock` on an `out.midi`, and a drum machine, a synth or another program
plays in time with the show. Wire in the node that makes the tempo: `chan.tap_tempo`,
`chan.beat_grid`, `chan.beat_analysis`, `chan.prolink_in` or `chan.midi_in`. To send controls through
the same node, put a `chan.merge` in between. MIDI clock goes out 24 times per beat, and start on the
first beat of a bar. Until then the other device waits, up to a bar. Set it to follow an external
clock. When the source corrects its beat, the clock runs up to 10 % faster or slower until it is right
again. When the source moves the first beat of its bar, stop and start go out on the next one. A
sound file played at another `speed` is followed at the tempo you hear. Through a break without beats
the clock goes on at the tempo from before. Stop
goes out when the source stops or the show is paused, when the node or its wire goes, and when penumbra
closes. A `chan.beat_analysis` stops it some seconds after the music ends. After a pause the start waits for the first beat of a bar again. One device takes the clock of
one `out.midi`.

From the control channel: `midi.status` (the devices, what is open, recent messages, the
clock's tempo), `midi.inject {device, bytes}` (bytes as if a device had sent them, to try a
project without the controller), `midi.send {device, bytes}` and `midi.config {enabled}`.

Under Windows a device may be open in one program at a time (unless Windows MIDI Services
is installed). If another program holds it, the node says so and penumbra tries again every
second.

### A control page in the browser

`chan.http_in` makes a web page a control surface: a phone or tablet on the same network, or
another program. **The built-in page:** add a `chan.http_in` and open `http://localhost:8090/`.
The page shows every `chan.slider`, `chan.button` and `chan.dropdown` with `show` ticked, in
the order of the show screen. Sliders drag, toggles switch, dropdowns offer their entries,
momentary buttons stay pressed while a finger is on them, several at once. All open pages and the show screen show the same values. A control that
is bound or locked is greyed out. The node's `page` param switches the built-in page off.
**Your own page:** the node serves the files in its `folder` (`www` in the project), so
`www/index.html` replaces the built-in page. With `bind` at `lan`,
other devices reach it at `http://<this computer's address>:8090/`; `http.status` and
[Helpers > HTTP](helpers.md#http) name the address. **Messages:** a JSON object of addresses and values, sent over a WebSocket at `/ws`,
as `POST /set`, or as `GET /set?fader=0.5`. `{"/fader": 0.5}` makes channel `fader`; an array
of numbers makes one channel per number (`xy_0`, `xy_1`); an array of arrays or of objects is a
table on the `table` output. Bind params to the channels as for OSC. **Show controls:** with
`params` at `controls` (the default), `{"/fade/value": 0.3}` moves the `chan.slider` `/fade`
flagged `show`, and `{"/look/value": "maze"}` picks an entry of the `chan.dropdown` `/look`. **Buttons:** `{"press": {"/go": true}}` holds the momentary button `/go`,
`{"press": {"/go": false}}` lets go. A page sends the press again every 250 ms while the finger
is down. penumbra lets go of a press that is not renewed for a second, and of every press of a
WebSocket that closes. A repeated press while held is no new press, so a held GO counts once.
Over `POST /set` or `http.send`, a press is a tap of one frame. **What comes back:** a WebSocket gets
`{"in": {...}, "chans": {...}, "controls": [...]}` whenever something changed, at most `rate`
times a second: what the node received, the channels at its input, and the show controls with
their values. A page from another site or a file cannot send. From the control channel:
`http.send {message}` sends as a page does, `http.status` lists clients and drops.

```html
<input id="f" type="range" min="0" max="1" step="0.01">
<pre id="back"></pre>
<script>
  const ws = new WebSocket("ws://" + location.host + "/ws");
  document.getElementById("f").oninput = (e) =>
    ws.send(JSON.stringify({ "/fader": Number(e.target.value) }));
  ws.onmessage = (e) =>
    (document.getElementById("back").textContent = JSON.stringify(JSON.parse(e.data).in));
</script>
```

### A clock per piece

Use `chan.clock` to start an animation at zero each time its scene appears.
By default, the clock starts when `run` rises to 0.5 or above. While `run` is off,
the clock stays at zero.

If one channel selects the scene, bind `run` to that channel and set `equals` to
the scene number. For example, if `last` on `chan.keyboard_in` selects scene 3,
bind `run` to `last` and set `equals` to 3. The clock now runs only while that value
is 3. The same setup works with a `chan.constant` bound to `last`.

After `length` seconds, `once` holds the final value, `loop` starts over and `free`
keeps counting. The outputs give elapsed time (`seconds`), the fraction of `length`
elapsed (`fraction`) and whether a full interval has elapsed (`done`). Seeking backwards
resets all clocks. To compare values elsewhere, set `op` on `chan.math` to `equal`.
The result is 1 when a equals b and 0 otherwise.

Hiding a scene doesn't reset its clock. A clock with `run` fixed at 1 keeps counting
when `tex.switch` or `tex.sequence` skips the scene. Clocks check `run` every frame,
even with thumbnails disabled or in a headless run.

**One after the other.** To open ten surfaces in turn, bind `position` of a `chan.stagger` to the
clock's `fraction` and set `count` to 10. Bind the first surface's opacity to its channel `value0`,
the next one's to `value1`, and so on. Raise `overlap` and a surface starts before the one before
it is done. Bind `position` to a `chan.slider` instead to move through the run by hand.

### Time of day

`chan.date_time` gives the computer's local date and time as channels. `hours` is the time of day
as one number: 18.75 is a quarter to seven in the evening. To fade a look in between 6 and 9 pm,
wire `chan.date_time` into a `chan.select` with `channels` at `hours`. Wire that into a
`chan.range` with `from` 18, 21 and `clamp` on, and bind the look's `opacity` to it. `weekday`
runs from 1 for Monday to 7 for Sunday.

To see the evening's look at noon, bind to a `chan.slider` for a while.

### Shows

Use `chan.sequence` to decide when each piece plays and `tex.sequence` to display it.
For example, the following show opens with a 21-second introduction. The second piece,
`faces`, lasts 10 seconds, including a two-second cross-fade into `pumpkin`.

- **`chan.sequence`** holds the steps and the show's clock. Its `steps` are one line per step:
  piece, seconds, the transition into the next step and its length.

  ```
  # piece    seconds  transition  length
  intro      21
  faces      10       fade        2
  pumpkin    10       black       1.5
  tiles      12       flash       0.6
  water      15
  ```

  `cut` (or nothing) cuts at the end of the step; `fade` cross-fades into the next piece over
  the step's last seconds; `black` fades this piece out to black over its last seconds and the
  next one cuts in; `flash` cuts to white at the end, and the white fades into the next piece
  over its first seconds. A step's seconds are its whole slot, its transitions included. Before
  the first step there are `lead_in` seconds of black, after the last the show ends in black (the
  last step's transition leads into it). Instead of `steps`, `file` may name a file with such
  lines or with JSON: `{"lead_in": 1, "steps": [{"piece": "faces", "duration": 10,
  "transition": "fade", "length": 2}, ...]}`; saving the file applies it.

  `names` lists the pieces in a fixed order (`intro faces pumpkin tiles water show`): piece k
  is input `in<k>` of a `tex.sequence` and gets a channel `run_<name>`. Steps naming a piece not
  in the list are left out with a warning. Left empty, the pieces are numbered as the steps first
  name them.

  **Cues by hand.** `hold` instead of seconds keeps a step on screen until `go` rises past 0.5;
  then its transition plays: `faces hold fade 2`. In a timed step, `go` ends the step early. A
  `go` during a transition does nothing, so a double press skips no cue. Bind `go` to a key's
  gate, a button on the show screen or an OSC trigger.

  **GO from a desk.** List the desk's GO address under `triggers` on the `chan.osc_in`
  (`/go`), and bind `go` to its channel. Each message is then one press: `/go 1` or `/go`
  alone, as QLab sends it. `/go 0` is a release and not a press. The channel is 1 for one
  frame per press, so a desk that never sends 0 moves the show on each time. A sender that does
  send `/go 0` counts its next `/go 1` only after a `/go 0`. A button held while it is sent again
  (an `out.osc` resends every channel once a second) is then one press. Two presses within
  one frame come out one after the other.

  **After a crash in show mode** the cue list goes on at the cue that was playing. A holding cue
  still holds, and the cues let go before stay let go. A timed cue may repeat up to a second.
  When the steps changed meanwhile, the show starts from its beginning.

  `run` (with `equals`, as for a clock) starts the show from its beginning each time it turns
  on; while it is off the show is black. `mode` `loop` plays it round after round. Its channels:
  `seconds`, `step` (counted from 0; -1 in the lead-in), `piece`, `from`, `to` and `mix` (the
  entries shown, a piece number, -1 for black or -2 for white, and the share of `to`), `done`,
  `length`, and `run_<name>` per piece, 1 while that piece is shown, also during its fades. Bind a
  piece's clock's `run` to its `run_<name>` and the piece starts from its beginning each time
  the show brings it in (a piece listed twice in a row runs on).

- **`tex.sequence`** makes the picture: wire the `chan.sequence` into its `sequence` input and
  each piece's picture into `in<k>`. It passes the piece shown on as it is and blends two during
  a transition; only the one or two inputs shown cook, the others cost nothing. Black and white
  are made by the node (at the size of the picture they blend with, else `width` x `height`),
  unless `black` or `white` are wired: a projector's output can take its own black and a white
  limited to what it reaches. An input not wired shows black. For pictures per projector, use
  one `tex.sequence` per output, all wired to the same `chan.sequence`.

### Video clips on cue

A `tex.video_file` starts its clip over from `start` in three ways:

- **`restart`** turning on. Bind it to a channel: each time the channel crosses 0.5 upwards,
  the clip starts over. A channel that stays at 1 does not restart again.
- **`restart_on_show`** on: the clip starts over each time it comes back into use after at
  least half a second out of it. A `tex.switch` with `inactive: skip` or a `tex.sequence`
  picking the clip counts. A switch with `inactive: cook` keeps every input in use, so its
  clips never come back. The editor's thumbnails do not count as use.
- **The `restart` button** in the param panel, or the command `video_file.restart {path}`.

The clip shows its first frame at once when the player holds it decoded: always for a clip
with `loop` off, and for a looping clip whose `start` is 0. Otherwise the first frame takes a
seek, a few frames on H.264, none on HAP. With `play` off, the clip jumps to `start` and holds
there.

**A cue from QLab or a lighting desk.** Add a `chan.osc_in` and send it `/scene <number>` from
the desk. When the desk is another machine, turn on the node's `lan`. Bind a `tex.switch`'s
`index` to the `scene` channel, set `inactive: skip` and turn on `restart_on_show` on each
clip. A GO then cuts to the clip's scene and the clip plays from its
start. For a fade, turn on the switch's `blend` and bind `index` through a `chan.filter`; the
incoming clip starts with the fade. To start the clip on screen over, send `/restart 1` and then
`/restart 0`, and bind the clip's `restart` to the `restart` channel. In a `chan.sequence`
show, bind `restart` to the piece's `run_<name>`, so a clip shown in two steps in a row starts
over in each.

A saved component could hold the same nodes, but the show itself (the steps, the row of
entries, the gates) is the native node; a component around a `chan.sequence` and its
`tex.sequence` nodes is only worth it to reuse a whole show setup.

### Scrubbing a clip

Bind a channel to `position` on a `tex.video_file`, and the channel says where the clip is, in
seconds. `play`, `speed` and restarts are ignored while it is bound. So a `chan.slider` moves
the clip by hand, an envelope pushes it forward on each hit, and a `chan.lfo` swings it back
and forth. A channel that stands still freezes the clip. A looping clip wraps: 5 s in a clip of
3.6 s shows 1.4 s of the next pass. Unbind `position`, and the clip plays on from where it
stands. The same channel on an `audio.file` with the same file scrubs its sound in step (see
[Playing sound files](audio.md#playing-sound-files)).

While scrubbed, the clip keeps up to 256 MB of decoded frames around the position: the whole
clip when it is short, about 85 frames of 1920 x 1080 (1.4 s at 60 fps), about 20 frames of 4K.
Moving back and forth within them shows each frame at once. A jump beyond them waits for the
decoder: about a tenth of a second for 1080p H.264, about half a second for 4K. The last frame
stays up meanwhile. HAP clips jump fastest, since each of
their frames stands alone.

**Jumps.** A change of `start` jumps there at once, and so does `position` set by hand. The
command `video_file.seek {path, seconds}` jumps without an edit. A looping clip stays in its
pass, so `loops` keeps counting.

## Paths

A node's path gives its location in the network. For example, `/noise1` is at the top
level and `/scene/noise1` is inside the component `scene`. Append a dot and a parameter
name to address a setting (`/scene/noise1.speed`). Append an index to select a single
value in a vector (`/t.translate.0`).

Wire sources in the project file, bindings and node references such as the `node`
parameter of `tex.select` can use absolute or relative paths. Relative paths start
at the level containing the referring node.

| Path | Meaning |
|---|---|
| `/a/b` | Node `b` inside the top-level component `a` |
| `x` | Node `x` at the current level |
| `sub/x` | Node `x` inside the neighbouring component `sub` |
| `../x` | Node `x` one level up |

Use relative paths within a component so that references still work when you move
the component or save it to a file.

## Components

A `comp.base` node contains a network. When you group nodes, penumbra creates ports
where wires cross the component boundary. Bindings and node references can cross
that boundary directly.

Each port corresponds to a node inside the component. For example, connect an image
to a component input and you can read it inside the component from `tex.in`. Connect
the processed image to `tex.out` to make it available outside. These nodes pass data
through the boundary. Use source nodes and nodes in the `out` family for files and
devices. The [port reference](reference/nodes.md#component-ports) lists the input and
output nodes for each data kind.

Commands name a component's sockets by the names of its port nodes. `node.connect` wires them,
and `chan.read`, `table.read`, `geo.info` and `node.snapshot` read them, with `output` set to
the port node's name (`/room` with `output: "colours"`). Without `output`, a read takes the
first output of the kind it reads.

- **Group:** select nodes and press Ctrl+G. Ports are added where wires cross.
- **Enter and leave:** I or a double-click goes in, U or the breadcrumb at the top left goes
  up. Wires from outside the level shown end in a stub labelled with where they go.
- **Dissolve:** the node menu moves the nodes back up.
- **Params of its own, by menu:** inside a component, the link button of a param opens a
  section named after the component. "Put on component" gives the component a param of that
  name, kind, range and value, and the inner param follows it. "Show on component" shows the
  inner param as a row of the component; the value stays inside. "follow preset" makes the
  param follow the component's `preset`. Each is one undo step (`comp.put_param`,
  `comp.show_param`, `node.bind`).
- **Params of its own, by text:** the component's `params` text ("edit params" under its rows)
  declares them, one per line. TouchDesigner calls these custom parameters. `@param preset choice(coral|maze) = coral
  -- the pattern` makes a param that the component holds, in the grammar of a shader header
  (the `//` may stay). It has a default, a range and a doc, and `node.set` and `node.bind` treat
  it like any param: a value it does not take is refused at once. `@group look` puts the params
  after it into a fold.
- **Inner nodes follow it:** bind an inner param to `parent.preset`, the param `preset` of the
  component the node sits in. TouchDesigner writes this `parent().par.Preset`. Every follower
  takes the component's value in the same frame, also when that param is bound itself. More
  under [Following a component's param](#following-a-components-param).
- **Exposed params:** an `@expose speed = noise1.speed` line (or just `@expose noise1.speed`)
  in the same text shows an inner param on the component. Setting it sets the inner param,
  which keeps the value and the range. Files from before this text existed listed these lines
  in a param `expose`; they load into `params`.
- **The component's rows** follow the order of the text. At the right end of each row, "used
  by step" names who follows it (a click lists them and goes there). A param nothing follows
  says its job instead: "writes 12" for a choice with presets, "restart rule" for a
  bool an `@reset` line asks, "restarts" for a name on an `@reset` line. "unused" marks a param
  with none of these: it changes nothing. A shown row names the inner param it sets
  (`step.feed`). A follower inside shows `parent.preset` in the components' turquoise; a click
  goes to the component. When a follower cannot take the value, the component lists the warning
  at the top of its panel and its node shows a warning badge.
- **Starting over:** a component's `reset` starts every node inside that remembers earlier
  frames over (feedback loops, simulations, trails, clocks), in each frame while it is on. Bind
  it to a key, such as a `chan.keyboard_in`'s `key_0`, and the key restarts the simulation;
  TouchDesigner users know this as a pulse parameter. A line `@reset preset seed` in the text
  starts the component over once when one of these params changes, by hand, by undo or through
  a binding. The new start uses the new value in the same frame. `@reset preset unless morph`
  counts only while the bool `morph` is off. The `reset` button in the
  panel's header restarts once. More in [comp.base](reference/nodes.md#compbase).
- **Presets:** `@preset preset=maze feed=0.029 kill=0.057` lines give the values that choosing
  an entry of a choice writes into the params. A `preset=*` line lists the params the presets
  write and the value every entry starts from. Choosing writes in the same edit, so one undo
  takes it back. Afterwards the values are ordinary values: tune them, and they are saved.
  While some differ from the entry, the choice's row says so (`feed, kill changed · back`), and
  "back" writes the entry's values again. Opening a project writes nothing. A choice bound to a
  key or a dropdown writes the entry and its values one frame after the binding changes,
  without an undo step. More in [comp.base](reference/nodes.md#compbase).
- **Mistakes in the text:** a line that declares nothing shows right below the text, with its
  line number and the reason. The other lines still work. A name may be declared once, and not as
  one of the component's own built-in params (`params`, `shelf`, `about`, `reset`).
- **Rename:** renaming a node (the name field at the top of the param panel, or `node.rename`)
  also rewrites the `@expose` lines and node references (`tex.select`'s `node`) that name it or a
  node inside it. One undo takes all of it back. Wires and bindings follow a rename by
  themselves. Params that name a node in plain text, such as `tex.scan`'s `projector`, keep the
  old name: fix them by hand.
- **Library:** "Save to the library" in the node menu writes a `<name>.comp.ron` file. The add
  dialog's `library` tab lists the project's `components/` folder, the library shared by all
  projects (`%LOCALAPPDATA%\penumbra\components`, or `PENUMBRA_LIBRARY`) and the content
  library that ships with penumbra (marked `penumbra`; the `library` folder beside the app,
  catalogued with a preview of each in [its README](../library/README.md)): effects for scanned
  objects such as water in a crate, a lamp going round a pumpkin, contour lines or a carved
  face. The tab shows one shelf at a time. A component names its shelf in its `shelf` param,
  in one or two levels such as `dmx` or `dmx/safety`. A new name makes a new shelf. Its
  `about` param says in one line what it does: the foot of the tab shows that line under the
  pointer, with `preview.png` from the component's folder if there is one. Typing searches all
  shelves, in the names, the shelves and the `about` lines. The shelf `mine` holds all your own
  components and the project's, also those that have a shelf of their own. A shelf whose
  first level is `mapping` or `simulations` puts the component into the add dialog's tab of
  that name instead, beside the node types there (`mapping/warps` goes there too): it is then
  on no shelf of the `library` tab, not even `mine`. Their place is at
  the right of the entry. Adding one adds a copy. The cross beside a user's library entry moves its file into a
  `removed/` folder beside it; penumbra's own cannot be removed.

Files a component refers to (a shader, an image) are relative to the project. A component in a
folder of its own, `<name>/<name>.comp.ron` (as all of penumbra's are), brings the other files
of that folder along: adding it copies them into the project's `library/<name>/`, which is where
its nodes name them (`library/water/water.wgsl`). A file the project has already is kept, so a
changed copy survives adding the component again; `comp.load` says what it `copied` and
`kept`. Its preview picture and notes stay behind. Saving a component does not collect its
files yet.

A wire or a binding in a component file that would close a loop costs only itself, as in
`project.ron`. The component is added with every node and every other wire. The status bar,
the log and the reply of `comp.load` (`left_out`, `file`) name the file and walk the loop. The
file keeps the wire. Saving the component over that file first copies it to
`<name>.comp.ron.bak` beside it, and the reply of `comp.save` names the copy (`backup`).

## Undo and the change log

The Changes panel shows one history for edits in the editor, commands from Claude
and changes to `project.ron` made in a text editor. Ctrl+Z or `history.undo` undoes
the latest edit, regardless of who made it. Moving several nodes in one drag or
arranging them automatically counts as one edit. To reverse an earlier change by
Claude while keeping your later edits, ask Claude to revert that specific change.

Live values received over OSC stay out of the history. Undo and redo leave those
values alone. If you edit the same parameter by hand, the history records that edit.

## Who is editing

While Claude edits the project, the editor turns dark blue. The title shows
"Claude is editing" and describes the current operation. You can still inspect the
network, select nodes and pin the viewer. To resume editing or move a node, click
"Take over" in the blue bar.

Claude can claim control after three seconds without an edit from you. The claim
expires after two minutes without a command. Individual commands sent without a
claim also turn the editor blue for five seconds after the last command. In that
case there is no bar and you can resume editing immediately.

## What the editor shows

| Indicator | Meaning |
|---|---|
| header colour | the family (components: turquoise with a double border) |
| red tint over the body | cook time: from about 2 % of a frame to full red at half a frame |
| white outline | selected |
| blue outline, fading | changed by Claude or the project file in the last seconds; also the nodes of the change under the pointer |
| badge | an error or a warning; the message is in the param panel |
| red badge and outline on a component | a node inside it is in error, at any depth; the tooltip names it |
| padlock | locked |
| "not cooked" | nothing needed the node since it last changed, so there is no current picture |
| dashed line | a binding (green), a node reference, or a wire into a feedback loop's `previous` |

**Errors keep the last good result.** A node that fails (a shader that does not compile, a
file that does not load) shows the error and keeps putting out what it made last, so a typo
during a show does not black out a projector.

**Thumbnails** follow the editor's options (right-click on empty canvas): always live, only
when free (nothing is cooked just for a thumbnail), or never. A live thumbnail cooks every
frame by default; the same menu lowers that to every 2nd, 3rd or 6th frame for large networks.
Both are project settings (`thumbnails` and `thumbnail_every` in `project.ron`), so a change is
undoable and travels with the project; `cook.thumbnails` over the control channel sets the same.
The thumbnails of a chain that a node skips (a look a `tex.switch` with `inactive: skip` does
not show) cook once a second at most. A picture is only shown while it is up to date; an
outdated one would be misleading. "Pause thumbnail" in a node's menu does the same for one node.

**Locking** a node (node menu, or the lock in the param panel) holds its current outputs: it no
longer cooks, whatever happens upstream, and its inputs may even be removed. Locked outputs are
kept across restarts. Use it for calibration results and anything expensive to make again.

**Notes** are comments on the canvas: a sand-coloured box of text, added as `ui.note` from the
add dialog's `system` tab. Its `text` param holds what it says. Double-click a note to write in
it on the canvas; Escape or a click outside ends writing, as one undo step. The param panel
edits the same text. A line starting with `# ` is a heading, one starting with `- ` a bullet,
and a name in backticks stands out. Drag a note to move it; drag its lower right corner to size
it (`width` and `height`). A note has no ports and changes nothing in the show. Wires run
across notes. **Arranging** (L) takes each note along with the nodes it lies on, or else with
its nearest node, at the same offset. A note that would then cover a node or another note moves
to the nearest free place. The demo and the examples use notes to explain their networks.

## The project directory

| | |
|---|---|
| `project.ron` | the network: nodes, params, wires, bindings, where each node sits in the editor, project settings. Written a second after each change |
| `layout.ron` | view state: pan and zoom, open sections, the right column's width, the viewer's aspect, the editor's other options |
| `state/` | what nodes hold across restarts (feedback loops, caches, locked outputs); ignored by git through its own `.gitignore` |
| `components/` | the project's own component files |
| `library/` | the files of components added from a library (`library/<name>/`) |
| `palettes.txt` | the project's own [palettes](#palettes), one per line |
| `project.ron.bak` | the file as it was before penumbra wrote over a file that did not load or held a wire that would close a loop; worth a line in a project's `.gitignore` |
| anything else | shaders, scripts, images, videos, meshes, referenced by relative path |

**Editing project files.** You can edit `project.ron` in a text editor. penumbra
merges the differences into your open project as one undoable edit, preserving
unsaved work. The file contains one node per line in sorted order, which makes
changes easy to review in Git.

The `pos` field stores a node's position in the editor. If it's missing, the editor
places the node and records the position on the next save. For format version 1
projects, penumbra imports positions and thumbnail settings from `layout.ron` when
you first open the project.

**Renamed nodes.** For example, if the file names `chan.speed`, penumbra loads
`chan.integrator` and writes the new name on the next save. Both `project.open` and
`project.info` list these changes under `renamed`. The `node.create` and `node.replace`
commands accept the old names and mention the substitution in the reply.

**Broken nodes.** If penumbra can't load a node, it opens the rest of the project and
inserts a placeholder (`node.broken`). Possible causes include an unknown node type,
an invalid input or an unsupported parameter value. The placeholder produces no data.
Read the error on the node, in the bar at the top of the window or under `broken` in
`project.info`.

You can rename or delete a placeholder. If you leave it alone, saving preserves the
original line. Correct that line in `project.ron` to replace the placeholder with the
working node.

**Loops on opening a project.** If a wire or binding would create an invalid loop,
penumbra omits the connection and loads all the nodes. The bar at the top of the
window and the log identify the connection. Both `project.info` and `project.open`
report it under `left_out`. The message traces the loop through each input.

```
the connection from /fb to /tail (input `in`) would close a loop: /tail -> /seed (`in`) -> /fb (`initial`) -> /tail (`in`)
```

For a loop of wires, penumbra omits the wire into the node whose path comes last in
sorted order. Bindings load after wires. A feedback node reads `initial` in the current
frame. Only `previous` introduces a one-frame delay. The same rules apply to component
files. The editor and control channel reject new connections that would create a loop.

**Before you save**, the original connection is still in the file. Opening and closing
a project without editing it leaves the file unchanged. To restore the connection,
remove another wire in the loop from `project.ron`. penumbra then merges the change.

**On the next save**, penumbra first copies the file to `project.ron.bak`, then writes
the project without the omitted connection. This applies to autosave after an edit,
`project.save` and closing the project after an edit. The bar and `project.info` still
list the connection. `left_out_backup` identifies the backup file. The warning clears
when you reopen the project or restore the connection by editing `project.ron`.

**Conflicts while the project is open.** If an external edit creates a loop, penumbra
displays "project file not merged" and identifies the loop. It suspends autosave and
leaves the file untouched until you fix the loop. The same applies if the file
can't be parsed or uses an unsupported format version.

**Overwriting a file that failed to load.** `project.save` can overwrite the file.
It first copies the unreadable file to `project.ron.bak`. The backup also applies when
saving a project with placeholders. There is only one backup. If it contains a wire
omitted on opening, copy it elsewhere before forcing a save. Replacing that backup
with the unreadable file clears the warning and can remove the last copy of the wire.

penumbra skips the backup if it wrote the current file itself during this session.
That preserves any earlier backup of an omitted wire or invalid text. If a required
backup fails because `project.ron.bak` is locked or read-only, penumbra writes nothing.
Move the old backup elsewhere or make it writable before retrying.

**When the last changes can't be written.** `project.open`, `project.new`, `project.demo` and
`project.example` refuse to leave a project whose changes can't reach `project.ron`. The
disk may be full, or the file holds an external edit that doesn't merge. The error names
the reason and the project keeps running. `project.save_as` writes the changes into the
copy, also when the original can't be written. `discard: true` opens the other project and
drops the changes. While a project is closing, edits to it are refused.
