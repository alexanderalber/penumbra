# projection-boxes

One projector lights a stack of boxes, a column and a ball. Every face is a surface of its own.
Look at `/view`.

The room is simulated. You can practise projection mapping here without a projector, and then
use the same network on a real object.

- `/surfaces` is a `tex.surface_mapper`. It holds 14 surfaces and makes the projector's picture.
  Most are quads, one for each face the projector sees. `column` is a quad whose top and bottom
  edges are bent. `ball` is a path with a soft edge.
- `/edges`, `/stripes`, `/cells` and `/rings` are shaders that draw the pictures. Several surfaces
  show the same picture, some of them only a part of it. `base_mid_r` and `small_r` show the
  stripes mirrored.
- Each picture goes through a `tex.level`, such as `/edges_level`. Its `brightness` follows a beat,
  and every face with that picture goes dark and lights up again.
- `/edges_beat` drives `/edges` and `/cells`, `/stripes_beat` drives `/stripes`. They take turns at
  120 beats a minute. `/rings_beat` is twice as fast as each of them.
- `/projector` is a `light.projector`. It throws the picture of `/surfaces` onto `/stack` from the
  place of `/beamer`. `/view` shows the room from `/eye`, which sways a little.

Try:

- Select `/surfaces`, click a face in the viewer and drag a corner. To see the light move on the
  box at the same time, first select `/view` and open it in a window of its own, with the arrow at
  the top right of the viewer.
- Turn on `pattern` on `/surfaces`: each surface shows a grid with its name.
- Select a face in `/surfaces` and press T or M: its picture turns by 90 degrees or is mirrored.
- Move a box: select a transform inside `/stack` and change `translate`. Then put the corners of
  its surfaces back on the box.
- Wire a video or a picture into `/edges_level` in place of `/edges`.
- `rate` on `/edges_beat`, `/stripes_beat` and `/rings_beat`: another tempo.

## With music

1. Add an `audio.device_in` and wire it into a `chan.beat_analysis`.
2. On `/edges_level` and `/cells_level`, click the link button beside `brightness` and choose `low` of
   the `chan.beat_analysis`.
3. Choose `high` on `/stripes_level` and `mid` on `/rings_level`.

Bass now lights the blue frames and the cells, treble the stripes.

## On a real object

1. Wire `/surfaces` into an `out.projector` and choose the display.
2. Set `width` and `height` on `/surfaces` to the projector's resolution.
3. Delete the surfaces and draw your own on the object.
   [Mapping without a camera](../../docs/mapping-without-camera.md#many-surfaces-a-picture-for-each-face)
   shows how.
