# Mapping without a camera

Use `tex.mapper` to align an image with a surface by eye. Watch the projection as you
drag corners and mesh points in the viewer. The projected image updates immediately.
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
