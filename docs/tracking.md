# Tracking

Use `tex.blob_track` to follow people, hands or spots of light in a video. Each detected
region (a *blob*) gets an ID that persists as it moves or briefly disappears. You can
read positions from a table or bind the output channels directly to parameters.

## Setting up

1. Connect `tex.video_in` (Tab > tex > video_in) to `tex.blob_track` (Tab > tex > blob_track).
   See [Camera](camera.md) for capture settings. Any `tex` input works, so you can test
   with a video file, or mask the image or cut out a part of it (`tex.crop`) before tracking.
2. **Capture the empty scene.** By default, `detect` is set to `background`. The tracker
   compares each frame to the first one. If someone was in view at the start, clear the
   scene and press **learn background** in the parameter panel. Press **in 5 s** if you
   need time to step out of view. From a script, use `blob_track.learn {path, delay?}`.
3. **Adjust sensitivity.** View `out` and adjust `threshold` until the tracker picks up
   the objects you want to follow. Use `show` to inspect each stage of detection.

You can also supply your own background through the second input, `background`. Use a
photo of the empty room (`tex.image_file`), a frame stored in `tex.cache` with `record`
off, or a generated image. While this input is connected, the tracker uses it for every
frame and ignores both background learning and `adapt`.

| `show` | what |
|---|---|
| `overlay` | Detected blobs have a bounding box and centre marker in a colour assigned to their ID. A dimmer outline shows the turned rectangle (see [Angle and sides](#angle-and-sides)). The rest of the image is darker. |
| `mask` | White pixels show the detected regions after `open` and `close`. |
| `difference` | Brightness indicates how much each pixel differs from the background. Mid-grey corresponds to the threshold. |
| `background` | The learned background. |

The `out` resolution matches the analysis resolution (`size` under "more").

If you see dark patches on a person in the overlay, those areas resemble the background.
For example, dark hair may blend into a dark cupboard. Better lighting usually helps
most. You can also lower `threshold` or increase `close`. If you see a blob where a
person used to stand, capture the background again with the scene empty.

## Detecting

- Set `detect` to `background` to include pixels that differ from the background by at
  least `threshold` in any colour channel (0 to 1 in linear light).
- Set `detect` to `bright` to include pixels with a luminance of at least `threshold`.
  This works without a background image. Use it for spots of light from a torch or
  laser pointer, or for a lit person in a dark room.
- `adapt` sets roughly how many seconds it takes to incorporate a lasting change, such
  as a moved chair, into the background. Inside a blob this takes ten times as long.
  A person standing still can eventually become part of the background. Set `adapt` to
  0 to keep the original background.
- `min_area` and `max_area` limit blob size as a percentage of the image. For example,
  `max_area` can prevent the whole room from registering as one blob when you switch
  on a light. With `adapt` enabled, the background adjusts to the new lighting.
- `max_blobs` limits how many blobs the tracker keeps. It retains the largest ones.

Under "more", `size` sets the analysis width in pixels. A width of 320 usually suffices
for tracking people across a room. Increase it for smaller objects. `open` removes specks
and lines thinner than twice its value in analysis pixels. `close` fills holes and joins
regions separated by less than twice its value.

## Following

The tracker predicts each blob's next position from its velocity. It matches detections
to nearby predictions within `reach`, a fraction of the image width. If a blob disappears,
the tracker reserves its ID for `hold` seconds. A match within that time and distance
keeps the ID. New IDs increase sequentially and the node never reuses them.

## Outputs

Coordinates range from 0 to 1, just like surface coordinates. The top left corner is
(0, 0) and the bottom right is (1, 1).

**`blobs`** contains a header row and one row per blob, sorted by ID.

| column | what |
|---|---|
| `id` | stays with the blob |
| `x`, `y` | centre of its pixels |
| `left`, `top`, `width`, `height` | its box |
| `area` | its pixels as a share of the picture |
| `age` | seconds since it appeared |
| `vx`, `vy` | speed in picture widths and heights per second, smoothed |
| `r`, `g`, `b` | its mean colour in the picture (linear) |
| `angle` | how far it is turned, in degrees counter-clockwise |
| `rect_width`, `rect_height` | the sides of its turned rectangle, as shares of the picture's width and height |

**`chans`** provides the current blob count (`count`) and a set of channels for each
tracking slot. The first slot has `id1`, `x1`, `y1`, `area1`, `angle1`, `rect_width1` and
`rect_height1`. For example, bind a
shape's position to `x1` and `y1` to follow the person in the first slot even as other
people enter and leave. A blob keeps its slot as long as it is tracked. New blobs take
the lowest available slot. All channels in an empty slot read 0. The `slots` parameter
under "more" defaults to 4.

### Angle and sides

`left`, `top`, `width` and `height` describe an upright box around the blob. The turned
rectangle fits a crooked blob better. It has the centre, the area, the proportions and the
direction of the blob. `angle`, `rect_width` and `rect_height` describe it.

**Angle.** 0 is upright. Positive angles turn counter-clockwise on the picture, like `rotate`
on `tex.primitive` and `rz` in a table of bodies. A new blob starts between -45 and 45, so
`rect_width` is the side closer to horizontal. From then on the angle follows the blob and
keeps the names of its sides. A note turned by 100 degrees reads 100. The angle stays between
-180 and 180 and jumps from 180 to -180 when a blob turns on past that point.

**Oblong blobs.** If one side is at least 1.3 times the other, the angle follows the long side.

**Square blobs.** The angle follows the sides. A square turned by a quarter looks the same, so
a square note put back a quarter turn further keeps its old angle.

**Round and irregular blobs** without a long side have no direction. A new one gets the angle 0.
A blob that loses its direction keeps the angle it had. A disc gets a square of the same area.

**Units.** `rect_width` is a share of the picture's width at any angle, and `rect_height` a share
of its height. To draw the rectangle with `tex.primitive`, bind `rotate` to `angle1` and `center`
to `x1` and `y1`. `size` counts in picture heights: use `rect_height1` as it is, and `rect_width1`
times the picture's width divided by its height.

Small blobs give rough angles. Raise `size` until a blob is at least 15 analysis pixels wide.

## Blobs in the coordinates of your content

The tracker's coordinates are those of the picture it gets. To draw something exactly where a
blob is on a wall, the camera's picture has to match your content first. Do this **before** the
tracker. The table, the channels, the angles and the mask then all fit the content. The way
depends on where you draw the content.

| your content | what to connect to the tracker |
|---|---|
| drawn in the camera's picture, each projector through its scan's map ([Scanning](scanning.md)) | the camera itself. Both already share their coordinates, on any shape and with any number of projectors |
| one picture on a flat surface, through one `tex.mapper` per projector | `camera_to_surface` from the library, below |
| drawn straight in the pixels of one projector, without a mapper | `tex.remap` with the camera as `in`, the `proj_to_cam` output of its `tex.scan` as `map` and `extend` on `zero`. Works on any shape |

If the surface is not flat, draw the content in the camera's picture. `camera_to_surface` cannot
follow a bend, and things that stick out of the wall appear shifted by their depth.

**`camera_to_surface`** is in the add dialog's `mapping` tab. It takes the part of the camera's
picture between four corners and shows it square-on. The corners are those of your content as the
camera sees them.

1. Connect `tex.video_in` to its `camera` input and its `out` to the tracker.
2. Set `width` and `height` to the aspect of your content. 1280 x 720 is plenty for a tracker.
3. Set the corners.
   - **From a scan.** Scan the projectors, then run `scan.content_corners` with the scan folders
     and the mappers in the same order:

         penumbra-cli ctl scan.content_corners '{"scans": ["scan/proj_a", "scan/proj_b"], "mappers": ["/map_a", "/map_b"], "node": "/camera_to_surface"}'

     Check `error_px` in the reply. A median above 3 camera pixels gives a warning: the surface
     is not flat, or a mapper changed since the scan. Leave `mappers` out if every projector
     shows the whole content without one.
   - **By eye.** Turn on **grid** on the mapper so the projector shows the content's edges. View
     the component's `guide` output. Change `corner_tl`, `corner_tr`, `corner_br` and `corner_bl`
     until its outline lies on the edges of the grid. The orange ring marks the top left.
4. Turn the grid off and view `out`. Your content should look the way you drew it.

Repeat step 3 when the camera, a projector or a mapper moves.

## Looking under an even light: `mode` `capture`

On a surface you project on, a tracker that looks all the time takes your own picture for blobs.
With `mode` set to `capture` it looks only when asked. Your content shows an even light for a
moment, the tracker takes one camera picture, and the content comes back. The blobs, the channels
and the mask stand still until the next capture. Use it for things that stay where they are, such
as notes on a wall or crates. A hand that moves needs a capture for every new position.

1. Bring the camera's picture into the coordinates of your content, as described above.
2. Add a `tex.constant` in a light grey and a `tex.switch`. Connect your content to `in0`, the
   grey to `in1` and the switch to the mappers or projectors.
3. Set `mode` on the tracker to `capture`. Bind `index` of the switch to the tracker's channel
   `light`:

       penumbra-cli ctl node.bind '{"param": "/switch.index", "from": "/tracker", "channel": "light"}'

   `light` is 1 while a capture needs the even light, else 0.
4. Set `wait` to more than the time the light takes to come back through the camera. `scan.capture`
   reports that time as `latency_ms`. Add 0.1 seconds to the larger value. The default of 0.25
   suits a camera that takes up to 0.15 seconds.
5. Clear the surface and press **learn background**. The tracker asks for the even light for this
   too. It has to be the light of the later captures: learn again after you change the grey, the
   room's light or the camera.
6. Put things on the surface and press **capture**.

**What starts a capture.** The **capture** button in the parameter panel, the command
`blob_track.capture {path, wait?}`, a channel bound to `trigger` that rises past 0.5, or the clock:
`every` sets the seconds from one capture to the next. A capture that is still going on ignores
the button, `trigger` and `every`.

**How long the light is on.** For `wait` and two more camera pictures, about 0.3 seconds in all.
The tracker ignores every picture that arrives during `wait`. It also skips the first one after
it, which may have been exposed too early.

**If the content is taken for blobs,** `wait` is too short. If blobs appear at bright or dark
spots of the wall, learn the background again. If the camera stands still, the tracker keeps the
old blobs and shows a warning.

**Tuning.** A change to `threshold`, `min_area` or another param looks at the captured picture
again. `size` counts from the next capture.

**Ids.** A blob keeps its ID from one capture to the next if it moved less than `reach`. For it to
survive a capture that misses it, set `hold` to more seconds than lie between two captures.
Blobs have no speed in this mode.

**`adapt`** follows the room's light from capture to capture, and things on the surface never
become background. A fixed exposure and white balance on the camera matter more here than in
`live`. Automatic ones react to the even light.

**The first capture becomes the background** if none was learned, and finds nothing. This also
happens after a change of `mode` and after a restart of penumbra.

## Blobs that push things

The library component [`blob_bodies`](../library/README.md#blob_bodies) turns each slot of `chans`
into a rigid body. People under a camera can then shove a heap of boxes, and projected balls bounce
off notes on a wall. With `body_width` at 0 a crooked note is a crooked box. Connect `chans` to the component and its `bodies` to a
`physics.rigid_bodies`. The [physics.bodies page](nodes/physics.bodies.md#a-trackers-blobs-as-a-driven-group)
shows the steps and how to enter the size of the room.

## Timing

The GPU scales down the image for analysis on the CPU. The node waits up to 4 ms for
the GPU to return the image. If the transfer takes longer, the node updates as soon as
the data arrives and skips any intervening frame.

## Not there yet

The tracker can't yet classify spots by colour. It can't follow things that move under projected
content: it finds them only at each capture. After a restart, you need to learn the background again.
