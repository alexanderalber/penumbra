# Mapping without a camera

Use `tex.mapper` to align an image with a surface by eye. Watch the projection as you
drag corners and mesh points in the viewer. The projected image updates immediately.
For an object with several faces, such as boxes or a facade, use
[`tex.surface_mapper`](#many-surfaces-a-picture-for-each-face).
For screens that stand in a room at any angle and show one 3D scene, use
[`view.screen_mapper`](#screens-in-a-room-a-window-for-each).
If you have a camera, [scanning](scanning.md) can align the projection pixel by pixel.

![A tex.mapper selected: its corners moved, a 5 x 5 mesh bent, the alignment grid on. A second mapper beside it shares the content, with a soft edge on its left](../assets/mapper.png)

## Before you start

- **Set up the projector.** Turn on `test` on `out.projector` or click **Align** in the
  [Helpers window](helpers.md#test-patterns). Adjust focus and zoom first. Use lens shift
  to position the image as accurately as you can. Digital corrections resample the image
  and can soften it slightly.
- **Connect the nodes.** Connect the content to `tex.mapper` and the mapper to
  `out.projector`. Set the mapper's `width` and `height` to the projector's resolution.
  You can do this automatically with **Optimize** in the Helpers window's
  [Resolution](helpers.md#resolution) section.

## Corners: a flat surface

1. Select the mapper. The viewer shows the projector image with a handle at each corner.
2. Turn on the alignment grid with the icon left of the picture (`pattern`). The projector
   displays the grid in place of the content.
3. Drag each handle until the corresponding grid corner lines up with the corner of the
   surface. Hold Shift to reduce the drag distance to a tenth. For precise adjustments,
   click a handle and use the arrow keys to move it one pixel at a time. Shift plus an
   arrow key moves it ten pixels. You can also type the handle's distance from its fitted
   place into `x` and `y` under the picture.
4. Turn the grid off.

If a handle goes beyond the edge of the image, zoom out with the mouse wheel or pan by
dragging with the right or middle button. The `handle` dropdown under the picture also
selects a handle you can't see. You can undo each drag separately. The reset icon in the
block under the picture restores all four corners and flattens the mesh.

Under *warp*, the corner parameters (`corner_tl`, `corner_tr`, `corner_br`, `corner_bl`)
use fractions of the projector image. A change of 0.1 moves a corner by a tenth of the
width or height. `region` selects the part of the content to project. `fit` determines
how it fills the image before you adjust the corners.

## Mesh warp: a surface that bends

On a column, curved screen or uneven wall, the corners may line up while the image
between them still looks distorted. Use a mesh to adjust the interior.

1. Align the corners first. Moving a corner later moves the whole mesh.
2. Under the picture, change `mesh` from **none** to **3 x 3**. Drag a grid point to bend
   the image smoothly around that point and its neighbours.
3. If you need finer control, increase the grid size up to **17 x 17**. The mapper
   resamples the existing adjustments onto the new grid.

You can also edit `warp` directly. Enter one line per row of points, with a `dx,dy` pair
per point in fractions of the image width and height. This allows up to 33 points per side.

## Many surfaces: a picture for each face

`tex.surface_mapper` puts many pictures onto many surfaces. A surface here is one face of the
object: a wall, a window, the side of a box. All of them lie in one projector's picture.

![A tex.surface_mapper selected: four pictures on the faces of a stack of boxes, a column and a ball. The column is selected, with handles on its corners and on its bent edges](../assets/surface-mapper.png)

| you have | use |
|---|---|
| one picture on one flat or bent surface | `tex.mapper` |
| one picture shared by several projectors | a `tex.mapper` for each projector |
| several faces, each with a picture of its own | `tex.surface_mapper` |
| screens at any distance and angle, all showing one 3D scene | a [`view.screen_mapper`](#screens-in-a-room-a-window-for-each) for each screen |

The [projection-boxes example](../examples/projection-boxes/README.md) simulates a projector and a
stack of boxes. You can practise there without a projector.

### The first surface

1. Add `tex.surface_mapper` from the add dialog's `mapping` tab. Set `width` and `height` to the
   projector's resolution.
2. Connect a picture to `in0` and the mapper to `out.projector`.
3. Select the mapper. The quad tool is already in hand. Drag a box in the viewer.
4. Drag the four corners onto the corners of the face. Shift, the arrow keys, the wheel and the
   right mouse button work [as on `tex.mapper`](#corners-a-flat-surface).
5. For the next face, take the quad tool left of the picture again. Ctrl+D copies the selected
   surface.

**Grid.** The grid icon left of the picture (`pattern`) shows a grid with its name on every
surface, on the projector too. Neighbours in the list have different colours.

**The block under the picture** belongs to the selected surface. Choose its `picture` there and
give it a `name`. The icons hide the surface, move it in front of others or behind them, copy it
and delete it. The dropdown lists every surface, the front one first. Escape in a number field
takes back what you typed.

**Delete** works while the pointer is over the picture. What it removes depends on what is selected:

| selected | Delete or Backspace |
|---|---|
| the surface, or the middle of a straight edge | removes the surface |
| a corner or point | removes that point and selects the next one |
| a corner or point of a shape with three points | removes the surface |
| a handle of a bent edge | makes the edge straight |

A quad without one corner becomes a path. Its picture then fills the box around the shape. Each
press is one undo step. Holding the key removes only one thing. The delete icon always removes the
whole surface.

### Shapes, parts and soft edges

- **Bent edges.** Drag the small square in the middle of an edge. Two round handles appear for the
  fine shape. A double click on the square makes the edge straight again. Use this for a column or
  an arch.
- **Paths.** The path tool draws any outline. Click its points, then click the first one again or
  press Enter. A path fits its picture to the box around the outline and does not correct
  perspective. Use a quad for a face seen at an angle.
- **Part of a picture.** The crop icon beside `picture` (key P) shows the input with a box. The
  surface shows what lies in the box. Two walls can share one video this way.
- **Turn and mirror.** The icons beside `turn` turn the picture on the surface clockwise by 90
  degrees (key T) and mirror it left to right (M) or top to bottom (Shift+M). The F beside them lies
  as the picture does. So does the name in the grid. For any other angle, put a `tex.transform`
  between the picture and the surface mapper.
- **Soft edge.** `soft` is the width of the fade in pixels. The fade starts at the outline and
  goes inwards.

### Fading a surface

To fade a surface, put a `tex.level` between its picture and the surface mapper.

- **`brightness`** makes the surface dark. At 0 it is black and still covers what lies behind it.
- **`opacity`** makes the surface transparent. At 0 what lies behind it shows through.

Surfaces that show the same input fade together. To fade one alone, connect the picture through a
second `tex.level` to the next free input, and choose that input as the surface's `picture`.

To fade with the music, click the link button beside `brightness` and choose a channel, for example
`low` of a `chan.beat_analysis`.

### When the projector was bumped

You can move all surfaces at once. You don't need to touch each one.

1. Put a `tex.mapper` between the surface mapper and `out.projector`, with the same `width` and
   `height`.
2. Turn on `pattern` on the surface mapper.
3. Select the `tex.mapper` and drag its corners until the grids lie on the faces again.

If the projector now stands in another place, faces at different distances can stay a little off.
Correct those on the surface mapper.

### Several projectors

- **A flat wall or facade.** Draw the surfaces once. Connect the surface mapper to one `tex.mapper`
  for each projector and [overlap them](#two-projectors-side-by-side-the-soft-edge).
- **An object with depth.** Each projector sees the object from another side. Give each one a
  `tex.surface_mapper` of its own, and connect the same pictures to all of them.

### Limits

- Two soft surfaces that share an edge leave a dark seam, because both fade inwards. Set `soft` to
  0 on both, or let the surface behind reach under the one in front.
- A surface whose corners cross keeps its last shape and the node shows a warning. Move one corner
  back.

## The same warp for other pictures: the UV map

The `map` output of `tex.mapper` holds the warp itself. Red and green say which point of the
input each projector pixel shows: 0, 0 is the top left, 1, 1 the bottom right. Use it to put a
second picture through the same corners and mesh, or to read the warp in a shader.

1. Connect `map` to the `map` input of `tex.remap`.
2. Connect the other picture to `in` of `tex.remap`. The picture can have any size.
3. Set `resolution` on `tex.remap` to `map`. The output then has the mapper's `width` and `height`,
   and the area outside the warped image is transparent.

With `resolution` on `in`, the default, the output is as large as the picture at `in`. If that
size differs from the mapper's, a thin line of wrong colours can appear along the edge of the
image.

Red and green are -1 where the mapper leaves the picture black, and blue is 0. Everywhere else
blue is 1. The maps of a scan mark empty pixels with -1 too. Soft edges and the alignment grid are
not in the map. The map changes only when the corners, the mesh, `region`, `fit` or a picture
size changes.

## Two projectors side by side: the soft edge

Connect the same content to two mappers. Use `region` to specify the x position, y
position, width and height of each projector's share as fractions of the full image.
These settings give the projectors a 10% overlap.

| mapper | `region` |
|---|---|
| left projector | `0, 0, 0.55, 1` |
| right projector | `0.45, 0, 0.55, 1` |

With `blend` enabled (the default), each image fades towards its edge so that the
overlap stays at full brightness. A wider overlap makes small alignment errors less
visible but reduces the total width you can cover.

1. Turn on the grid on both mappers. The first two grids are red and cyan. Where their
   lines coincide, they appear white.
2. Align the first projector using its corners. Then drag the second projector's corners
   until the grid lines coincide in the overlap.
3. Turn the grid off. If the overlap looks too bright, raise `blend_gamma` under *more*
   slightly. If it looks too dark, lower it.

**Brightness.** If one projector is brighter, lower its `gain` under *colour* on
`out.projector` until the two halves match. With a camera, `projector.match` can match
both brightness and colour.

**Black levels.** Even when displaying black, a projector emits some light. In the
overlap, light from both projectors can produce a grey band in dark scenes. Manual
blending leaves this band visible. With a camera, `projector.flatfield` can raise the
black level outside the overlap to match it
([Helpers](helpers.md#even-light-across-a-projector-and-black-in-overlaps)).

**Stacked projectors.** To double the light over the same area, give both projectors
the full `region` and turn `blend` off.

## Screens in a room: a window for each

`view.screen_mapper` turns a screen into a window onto a 3D scene. The screens can stand anywhere in
the room, near or far, turned, tilted or on their side: twenty old television sets, for example. Seen
from one position, the scene continues from screen to screen. TouchDesigner calls this *quad
reproject*.

![Eight television sets hanging at odd angles. Seen from the viewer's position on the left, a striped ring and two beams continue from set to set. Seen from the side on the right, the parts do not meet](../assets/screens-in-a-room.jpg)

The pictures are right from the viewer's position only. People elsewhere see lines break between the
screens. To follow one person, [bind `viewer` to a tracker](#follow-a-person).

The [screens-in-a-room example](../examples/screens-in-a-room/README.md) simulates a room with eight
sets.

### Connect a screen

1. Add `view.screen_mapper` from the add dialog's `mapping` tab.
2. Connect it to the `camera` input of a `tex.render`. Connect the 3D scene to `geo`.
3. Set `width` and `height` of `tex.render` to the aspect ratio of the screen, such as 640 x 480 for
   a 4:3 set. The picture always fills the screen from corner to corner.
4. Connect `tex.render` to an `out.projector` and choose the display.
5. Repeat this for every screen, with the same scene and the same `viewer`.

Place the scene in the same metres as the room. What lies behind a screen in the room appears
behind its glass.

### Measure the screens

1. Choose an origin, for example a mark on the floor under the middle screen. Seen from the viewer,
   x goes to the right, y goes away from the viewer and z goes up.
2. Measure x, y and z of all four corners of each screen. Measure the lit picture without the frame.
   A plumb line from the corner to the floor makes x and y easy to read.
3. Enter them in metres as `top_left`, `top_right`, `bottom_right` and `bottom_left`. These are the
   corners of the picture. On a set that lies on its side, `top_left` is where the picture's top
   left corner is now.
4. Measure where the viewer's eyes are and enter that as `viewer`.

**Check.** The node shows the width and height that follow from your corners. Compare them with the
real screen. The node uses the flat rectangle nearest to your corners. It warns when a corner is more
than 1 cm and more than 1 % of the diagonal away from it. Far larger errors stop the node, for example
two swapped corners. To see all screens in the room, connect their `screen` outputs to a `geo.merge`
and look at it in the viewer. The rectangles need only the corners, so you can check them before you
enter `viewer`.

**Hidden edges.** Many old sets hide the edge of the picture behind the frame. Put a `tex.mapper`
between `tex.render` and `out.projector`, turn on its `pattern` and pull the corners in until the
whole grid is visible. Then measure the corners of the grid.

**Projected screens.** A projector's picture on a flat wall works as a screen, too. Align it with a
`tex.mapper` to four marks on the wall, and enter the marks as the corners.

### Follow a person

Bind the three numbers of `viewer` to a tracker that gives the position in the metres of the room.

**Past a screen.** The picture needs a viewer in front of the screen. When the person comes closer to
the screen's plane than a tenth of its diagonal, `view.screen_mapper` holds the viewer at that
distance: 5 cm for a 20 inch set. Behind the plane it does the same. The picture goes on without a
jump and still follows the person sideways and up and down. The node shows a warning meanwhile.

**Limit the position.** Seen from a steep angle, the picture shows what lies far to the side and moves
fast. To stop earlier, wire the tracker into a `chan.select` for one coordinate and that into a
`chan.range`. Turn `clamp` on and set `from` and `to` to the same two limits, such as -4, -1 for y.
Bind that coordinate of `viewer` to the `chan.range`. A limit also catches a tracker that reports
0, 0, 0 while it sees nobody.

**Wrong way round.** The warning also appears when the viewer stands in front but the corners were
entered from behind. The node then says how far behind the screen the viewer is. Swap the left and
right corners.

### In front of the glass

Parts of the scene can stand between the viewer and a screen. With `in_front` on `show`, the
default, they are drawn. They continue on the neighbouring screens, which matters when the
screens stand at different distances. With `cut`, each picture starts at its glass.

### Connect many screens

Each screen needs a video signal of its own.

- **One output per screen.** Use one `out.projector` for each display. Most graphics cards have up
  to four outputs.
- **A video wall controller** cuts one signal into parts, for example 4K into four times Full HD.
  Use one `out.projector` per screen, all with the same `display`. Set `viewport` to the part:
  `0, 0, 0.5, 0.5` is the top left quarter, `0.5, 0, 0.5, 0.5` the top right one. Four outputs with
  such a controller each drive 16 screens.
- **A plain splitter** repeats the same picture on all its outputs. All screens behind it show the
  same part of the scene.

A 4:3 set behind a converter often gets a 16:9 signal and squeezes it. Keep `tex.render` at 4:3 and
set `fit` on `out.projector` to `stretch`. The set then squeezes the picture back into shape. A
`tex.render` at 16:9 that fills such a set is right, too. `tex.render` warns about the aspect ratio
because it does not know the converter.

Each screen is a render of its own. Keep `width` and `height` at what the screen can show: 640 x 480
is enough for an old set.

### A flat picture or video across the screens

- **All screens in one plane,** as on one wall: you don't need the 3D scene. Give each screen a
  `tex.mapper` with the same input, and set `region` to the part of the picture the screen covers.
  Turn `blend` off. The picture is then right from every position. `region` is always upright, so
  for a screen that hangs crooked use the next way.
- **Screens at different distances or angles:** put the picture into the 3D scene. Connect it to a
  `mat.constant`, put that on a `geo.primitive` with `shape` `plane` and render it through the
  `view.screen_mapper` nodes. Choose the plane's distance and size so that it fills the screens as
  seen from the viewer.

## Masks: light only part of the surface

Select `tex.shapes` to draw a mask. The tools appear left of the picture.

- With **rect** or **ellipse**, drag a box to set the shape's bounds.
- With **poly**, click to add points. Double-click, press Enter or click the first
  point to close the polygon.
- With **select**, move a shape or drag its handles.

The block under the picture shows the selected shape. Set its size there, or its `repeat` for
a row or grid of copies and the distance between them (`every`), all in pixels.

Each shape has a tag. Use `tag` to choose which tags to include in the mask.
Set `op` on `tex.composite` to `multiply`. Connect the content to `in0` and the `mask`
output of `tex.shapes` to `in1`. Black areas in the mask keep the wall dark.

The position of `tex.composite` in the network determines whether the mask moves when
you adjust the mapping.

- **Before the mapper.** The mask moves with the content as you adjust the corners and
  mesh. Use this for features in the image, such as the windows of a facade. Set `width`
  and `height` on `tex.shapes` to the content dimensions.
- **After the mapper.** The mask stays fixed in projector coordinates. Use this to keep a
  stage edge, door or row of seats dark. Set `width` and `height` on `tex.shapes` to the
  projector resolution.

Shape coordinates run from 0 to 1, starting at the top left. Apply `tex.blur` to soften
the mask edge. To fill or animate each shape independently with pulses, chases or ripples,
connect the `id` output of `tex.shapes` to the `id` input of `tex.shape_content`.

## A 3D model of the object: Model mapping

If you have a 3D model, match corners on the model to the same corners on the physical
object. This gives `tex.render` a camera aligned with the projector. Choose corners where
faces meet in at least three different orientations. A model built from plates usually
has many suitable corners. An organic mesh may have few or none.

1. Add `mapped_camera` from the add dialog's `mapping` tab. Wire the model into
   its `geo` input and its `guide` output into the `out.projector`. Set `width` and `height` to
   the projector's resolution.
2. Click **Open mapping** in the parameter panel.
3. Click a corner on the model. Drag to rotate, right-drag to pan and use the wheel to zoom.
4. Click or drag in the projector image until the projected crosshair sits on the matching
   physical corner. The arrow keys move the crosshair by one pixel, or ten with Shift.
   Press Enter to record the point.
5. Repeat for at least six points. From the sixth point onwards, penumbra updates the fit
   after every point and uses it to predict where to place the next crosshair.
6. Click **Lines** to project the model's edges onto the object. The window shows the
   error in pixels and marks outliers in red. Use **Move** or **Remove** in the point
   list to correct them.
7. Connect `out` on `mapped_camera` to the camera input of `tex.render`. Replace the
   `guide` connection to `out.projector` with the rendered image.

To start over, click **Discard fit** in the parameter panel. The `calib.points` commands
provide the same controls over the control channel.

## From the control channel

Dragging a handle changes the corresponding parameters. You can also set them with `node.set`.

    penumbra-cli ctl node.set '{"path": "/map_a", "params": {"region": [0, 0, 0.55, 1], "corner_tl": [0.02, -0.01]}}'

Use `projector.test {on, pattern}` to switch test patterns on all projectors and
`res.optimize` to set resolutions. If you add a camera later, specify each mapper in
its [`tex.scan` node](scanning.md#the-scan-button-texscan) to align the projectors
automatically. Any manual mesh warp still applies to the aligned image.
