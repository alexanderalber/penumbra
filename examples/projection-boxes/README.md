# projection-boxes

One projector lights a stack of boxes, a column and a ball. Every face has a picture of its own.
Look at `/view`.

The room is simulated. You can practise projection mapping here without a projector, and then
use the same network on a real object.

- `/surfaces` is a `tex.surface_mapper`. It holds 14 surfaces and makes the projector's picture.
  Most are quads, one for each face the projector sees. `column` is a quad whose top and bottom
  edges are bent. `ball` is a path with a soft edge.
- `/edges`, `/stripes`, `/cells` and `/rings` are shaders that draw the pictures. Several surfaces
  show the same picture, some of them only a part of it.
- `/beat` fades the surfaces. Its channels `left` and `right` belong to the groups `left` and
  `right`, the faces turned to either side. They take turns at 120 beats a minute. The channel
  `ball` belongs to the one surface of that name.
- `/projector` is a `light.projector`. It throws the picture of `/surfaces` onto `/stack` from the
  place of `/beamer`. `/view` shows the room from `/eye`, which sways a little.

Try:

- Select `/surfaces`, click a face in the viewer and drag a corner. To see the light move on the
  box at the same time, first select `/view` and open it in a window of its own, with the arrow at
  the top right of the viewer.
- Turn on `pattern` on `/surfaces`: each surface shows a grid with its name, in the colour of its
  group.
- Move a box: select a transform inside `/stack` and change `translate`. Then put the corners of
  its surfaces back on the box.
- Wire a video or a picture into `/surfaces` in place of `/edges`.
- `rate` on `/left_beat`, `/right_beat` and `/ball_beat`: another tempo. The ball runs twice as
  fast as the sides.

## With music

1. Add an `audio.device_in` and wire it into a `chan.beat_analysis`.
2. Wire that into a `chan.rename` with `names` set to `low=left high=right mid=ball`.
3. Wire the `chan.rename` into `level` on `/surfaces`, in place of `/beat`.

Bass now lights the left faces, treble the right ones.

## On a real object

1. Wire `/surfaces` into an `out.projector` and choose the display.
2. Set `width` and `height` on `/surfaces` to the projector's resolution.
3. Delete the surfaces and draw your own on the object.
   [Mapping without a camera](../../docs/mapping-without-camera.md#many-surfaces-a-picture-for-each-face)
   shows how.
