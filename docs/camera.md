# Camera

Use `tex.video_in` to capture video from a webcam or a camera connected to an HDMI capture
card such as the Elgato Cam Link. To follow people, hands or spots of light in the video,
see [Tracking](tracking.md).

## Setting up

1. Add `tex.video_in` (Tab > tex > video_in). By default the node opens the first camera
   on the system. To choose another, use the `...` menu next to `device` or type part of
   its name, such as `Cam Link`.
2. Use the `...` menu next to `mode` to choose a resolution, frame rate and pixel format.
   Leave the field empty (`auto`) for the largest resolution available at the camera's
   highest frame rate. You can also specify just one requirement, such as `@30` for
   30 fps at any resolution, `1280x720` or `YUY2`.

The feed stays live when you pause the show. The node updates when a frame arrives and
displays the latest frame. If nothing uses the feed, the node skips frames without queuing
them. If you unplug the camera, the node displays the last frame and a warning. It tries
to reconnect every two seconds.

A camera that opens but sends no frame for 15 seconds shows an error on the node. So does one that
stops for 5 seconds after it was running, or for four frames at a very low frame rate. The node
goes on as soon as a frame arrives.

Some camera drivers stop answering when the camera is unplugged. 30 seconds after the error, the
node opens the camera again without waiting for the driver. After four such attempts it asks you
to restart penumbra. The attempts count for the camera: switching the node off and on or adding
another one does not start them over.

The node skips frames that are byte-for-byte identical to the previous one. For example,
a camera sending 30p over a 60 Hz HDMI connection repeats each frame. A Cam Link may
report 59.94 fps, but only about 30 frames per second are new. Including the duplicates
would give a motion reading of zero every other frame and skew the average. For 60 new
frames per second, set the camera's HDMI output to 60p.

If the node can't open the camera, check whether OBS, a browser or another application is
using it. On most systems only one program at a time can open a camera.

## Modes and colours

The node reads four 8-bit Y'CbCr formats (NV12, I420, YUY2 and UYVY). Other formats,
including MJPEG, RGB and 10-bit modes, appear greyed out in the menu. Rearranging the
pixel data takes the capture thread a few milliseconds per 1080p frame. As with video
files, colour conversion runs on the GPU.

`@60` also matches 59.94 fps (60000/1001), the rate many cameras use for "60 fps".
The camera's HDMI output determines which modes a Cam Link 4K offers. For example,
with a 1080p60 signal, the card offers 1080p60 in NV12, I420 or YUY2.

If blacks look grey or shadow detail disappears, check `range` under "more". Match it to
the camera's Y'CbCr output. In `limited` range, black is 16 and white is 235. In `full`
range, black is 0 and white is 255. The default, `auto`, uses the range the camera reports
and assumes `limited` if the camera doesn't specify one.

## The `info` output

| channel | what |
|---|---|
| `fps` | frames per second arriving, measured over two seconds |
| `delay_ms` | from the camera driver's timestamp to penumbra having the frame |
| `age_ms` | from penumbra having the frame to this cook |
| `frames` | frames received since the camera was opened |
| `dropped` | frames lost before they reached penumbra, judged by gaps in the camera's timestamps |

`delay_ms` and `age_ms` exclude the camera's internal processing, HDMI transmission
and capture card latency. All three precede the driver's timestamp. To measure the
full delay from a change in the scene to the projected image, film the projection
with the camera.

## Commands

`video_in.devices` lists cameras and modes, `video_in.status` the open streams (fps, dropped,
delay, error), `video_in.config {enabled}` switches all cameras off and on for this run. See the
[command reference](reference/commands.md).

Camera input currently requires Windows (Media Foundation). On other systems the node
reports that camera capture is unavailable.

## Noise

In a dark room, camera noise can make the projected image flicker or cause false detections
in a tracker. Connect `tex.video_in` to `tex.denoise`. In still areas, the node averages
successive frames. When the change exceeds `motion`, the node uses the new frame
immediately and smooths neighbouring pixels within that frame (`spatial`) while preserving
edges. This takes about half a millisecond per 1080p frame.

- If noise still flickers, raise `motion`. If moving objects leave trails, lower `motion`
  or `frames`.
- For grain, adjust `frames` and `spatial`. For coloured speckles, adjust `color_frames`
  and `color_spatial`. You can usually smooth colour more than brightness before the
  image looks soft.
- `frames` controls how quickly the average responds. Each new frame has a weight of
  `1 / frames`, so fractional values such as 2.5 work. You can vary it continuously
  with a channel.

## Motion

Connect `tex.video_in` or `tex.denoise` to `tex.optical_flow` to measure how far each
part of the image moved between frames. Turn on `colors` to see the result. Hue shows
direction and brightness shows speed. Motion of 1/80 of the image width per frame gives
full brightness.

With `colors` off, the node outputs a motion map. Under "more", `size` sets its width
(default 320 pixels). Red measures horizontal motion in image widths per frame and green
measures vertical motion in image heights per frame. Positive values mean right or down.
Blue is zero unless you enable `confidence` under "more". It then ranges from 0 to 1
and indicates how reliably the node could estimate motion at that pixel.

- **Suppress noise.** Even a stationary camera can show apparent motion of 0.05 to 0.15
  pixels per frame due to noise. `threshold` fades out slower motion below the specified
  speed. Both figures use pixels at the analysis resolution.
- **Fill in uniform areas.** A plain wall gives no clues about motion. A straight edge
  reveals only motion perpendicular to it. `fill` propagates motion from edges into
  uniform areas of the same object while respecting boundaries with the background.
  Each round doubles the distance covered. Four rounds reach about 30 pixels at the
  analysis resolution. Increase the number of rounds for large uniform objects, or
  set it to 0 to inspect the raw estimates.

To find a pixel's previous position, subtract its motion from its current position.
For example, use `tex.displace` with `midpoint` set to 0 and `weight` set to -1, -1
to align the previous frame with the current one. Positive weights move the image
in the direction of motion.

Under "more", each additional `levels` step doubles the maximum speed the node can
track. `iterations` sets the number of refinements per level. A larger `window` gives
smoother results. A smaller one helps distinguish nearby moving objects.

At the default settings, processing takes about 3 ms of CPU time per new frame. Most of
that time goes into submitting work to the GPU (two passes per level, one per iteration
at each level and one per `fill` round). The GPU itself takes little time.
