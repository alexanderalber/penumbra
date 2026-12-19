# Tracking

Use `tex.blob_track` to follow people, hands or spots of light in a video. Each detected
region (a *blob*) gets an ID that persists as it moves or briefly disappears. You can
read positions from a table or bind the output channels directly to parameters.

## Setting up

1. Connect `tex.video_in` (Tab > tex > video_in) to `tex.blob_track` (Tab > tex > blob_track).
   See [Camera](camera.md) for capture settings. Any `tex` input works, so you can test
   with a video file or crop or mask the image before tracking.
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
| `overlay` | Detected blobs have a bounding box and centre marker in a colour assigned to their ID. The rest of the image is darker. |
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

**`chans`** provides the current blob count (`count`) and a set of channels for each
tracking slot. The first slot has `id1`, `x1`, `y1` and `area1`. For example, bind a
shape's position to `x1` and `y1` to follow the person in the first slot even as other
people enter and leave. A blob keeps its slot as long as it is tracked. New blobs take
the lowest available slot. All channels in an empty slot read 0. The `slots` parameter
under "more" defaults to 4.

## Blobs that push things

The library component [`blob_bodies`](../library/README.md#blob_bodies) turns each slot of `chans`
into a rigid body. People under a camera can then shove a heap of boxes, and projected balls bounce
off notes on a wall. Connect `chans` to the component and its `bodies` to a
`physics.rigid_bodies`. The [physics.bodies page](nodes/physics.bodies.md#a-trackers-blobs-as-a-driven-group)
shows the steps and how to enter the size of the room.

## Timing

The GPU scales down the image for analysis on the CPU. The node waits up to 4 ms for
the GPU to return the image. If the transfer takes longer, the node updates as soon as
the data arrives and skips any intervening frame.

## Not there yet

The tracker can't yet classify spots by colour, mask out the projector's own light or
map camera positions to surface coordinates through calibration. After a restart,
you need to capture the background again.
