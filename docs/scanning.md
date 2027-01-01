# Scanning: projecting onto objects

Draw the content once in the camera image. If two projectors cover the same object, both
should put the same part of the image on it. To align them, each projector displays a
series of structured light patterns while the camera records the scene. The scan maps
projector pixels to camera pixels. It also provides the measurements needed to mask
individual objects and blend overlapping projections.

Choose a method based on the surface.

- **Objects in front of a wall.** Scan the empty wall first. Put the objects in place,
  scan again and use `scan.objects` to identify their outlines.
- **A mostly flat relief panel.** `scan.relief` produces height maps and light masks
  from one scan per projector.
- **Flat faces mixed with other objects**, such as a pumpkin on a crate. `scan.scene`
  detects faces and objects in one scan per projector. If you know a face's aspect ratio,
  you can also get a front view of it. Use `scan.regions` to group faces into areas such
  as the front, side and lid of each crate and leave the floor dark.
- **A separate clip for each face.** Give the designer a template from `scan.face_template`.
  Use `tex.face_content` to project the finished clip onto the corresponding face.

For flat or gently curved surfaces, you can also
[map without a camera](mapping-without-camera.md) by adjusting corners and a mesh by eye.

Each step is available as a [command](control.md). Paths are relative to the project
directory. The commands save the results as files that `tex.image_file` can read.
During the show, applying the scan takes just a `tex.remap` lookup and a multiplication
per projector. The final section shows how to light a relief with two projectors,
starting with an empty project.

## The scan button: `tex.scan`

Add one `tex.scan` node per projector. Set these parameters on each node.

- `projector` identifies the `out.projector` node.
- `camera` identifies the `tex.video_in` node. Use the same camera for all projectors
  you want to scan together.
- `folder` sets the parent directory for the results. With the default `scan`, the scan
  for `/proj_a` goes into `scan/proj_a`.
- `mapper` optionally identifies the `tex.mapper` that feeds the projector. Set it on
  every node if you want automatic alignment.

Under *more*, `settle`, `level`, `second_level`, `fill`, `coding` and `gamma` work as
in `scan.capture` below. A nonzero `second_level` adds a second pass at that brightness
(see "Two levels"). For `coding` and `gamma`, see "Finer than a pixel".

Click **scan** on any of these nodes. The scan runs on each projector that shares the
camera, one at a time. While one projector displays patterns, the others display black.
The rest of the network keeps running. If all the nodes specify a mapper, `scan.align`
aligns the projections in one undo step. `scan.blend` writes blend weights and smoothed
maps to the scan folders.

The parameter panel shows the current step and progress. A bar along the bottom of the
node also shows progress. Click **cancel** to stop before the next image. Files from
earlier scans remain available. The final status stays in the panel. Errors also appear
on the node and in the log.

Each node retains these outputs until a new scan replaces them.

| output | what |
|---|---|
| `proj_to_cam` | the projector-size map into the camera's picture, for `tex.remap`'s `map`; smoothed within the decoded area (`smooth`, on) |
| `weight` | the blend weight (1 everywhere for a projector alone, or before a blend); multiply the projector's picture by it |
| `scene` | the scene as the projector sees it, for drawing or tracing masks |

You can reopen the project without scanning again. The nodes read the files in the scan
folders and pick up changes to them. For example, rerun `scan.blend` with masks and
`"into_scans": true` to update the weights.

From the control channel, use `scan.run` to scan all `tex.scan` nodes or pass
`{"nodes": [...]}` to select a subset. Set `"wait": true` to receive a report when the scan finishes.
Use `scan.status` to check progress and `scan.cancel` to stop.

    penumbra-cli ctl scan.run '{"nodes": ["/scan_a", "/scan_b"], "wait": true}'

Use the commands below to extract heights and object masks from the same scan folders.
Load their output files with `tex.image_file`.

## 1. Scan: `scan.capture`

Darken the room and keep the scene still. Connect the camera through `tex.video_in`.
Disable auto exposure, DRO and auto HDR. Set a fixed exposure low enough to avoid clipping
the whites. Then run the capture command.

    penumbra-cli ctl scan.capture '{"camera": "/cam", "projectors": ["/proj_a", "/proj_b"]}'

The command scans one projector at a time. Omit `projectors` to scan every active
`out.projector`. All other active projectors display black, even those outside the list,
so their light doesn't interfere. Only the displayed output changes. The network stays
intact and the projectors resume their previous output even if the command fails.

The patterns use the projector's native pixels and bypass colour correction. A projector
dimmed by `projector.match` still displays the patterns at full contrast. At 1920 x 1080,
the default scan captures 54 images per projector at about a quarter of a second each.
It combines Gray-code stripes with sine waves (see "Finer than a pixel"). Plain Gray code
(`"coding": "gray"`) takes 2 + 2 (log2 width + log2 height) images, 46 at 1920 x 1080.

**Camera check.** The scan compares pictures, so the same light must always give the same
picture. A camera that sets its exposure, white balance or dynamic range by itself spoils that.
Before the first projector's patterns, penumbra therefore shows black, white and white at half the
signal, and films each of the lit pictures for 0.8 seconds. This takes about 3 seconds once per
scan. You get a warning in these cases:

| what the camera shows | likely cause |
|---|---|
| the picture gets more than 8 % brighter or darker while the projector stands still | automatic exposure or gain, changing light in the room |
| the colours shift by more than 6 % meanwhile | automatic white balance |
| half the signal looks more than 70 % as bright as the full one. 20 % to 50 % is usual | fast automatic exposure, dynamic range (DRO, HDR), dynamic contrast in the projector |

The scan goes on in any case. Set exposure, gain (ISO) and white balance to manual, turn off
dynamic range, and scan again. The reply has the measurements in `camera_check` as shares:
`still_change`, `colour_change` and `half_signal`. If the camera clips the white everywhere, the
last one is empty. `"check": false` skips the check.

The check itself can fail, for example when the camera sends no picture for longer than `timeout`.
You then get a warning with the reason, the reply has no `camera_check`, and the scan goes on.

**Timing.** During the scan, penumbra measures how long it takes for a change in the output
window to appear in the first camera frame. The report lists both transitions under
`latency_ms`, from black to white (`rise`) and white to black (`fall`).

After displaying each pattern, penumbra waits for the measured latency plus one frame and
a settling time (`settle`, 0.05 seconds by default). It checks that the image has changed
since the last capture. Very fine stripes may be invisible to the camera. If the image
doesn't change, capture can proceed once twice the measured latency has elapsed.

With `verify` enabled (the default), two consecutive camera frames must agree.
After `retries` disagreements (default 3), penumbra captures the image anyway and issues
a warning. For the coarsest stripes, the pattern and its inverse should differ clearly
where the projector illuminates the scene. If they don't, penumbra retries the pair once.

The results go into `out` (default `scan/`), one folder per projector named by its path
(`/proj_a` is `scan/proj_a/`):

| file | what |
|---|---|
| `cam_to_proj.exr` | camera size; per camera pixel the projector position (red, green, 0 to 1), -1 where none |
| `proj_to_cam.exr` | projector size; per projector pixel the camera position, blue 1 where measured, 0.5 where filled in from a neighbour, -1 where none |
| `scene.png` | the scene as the projector sees it |
| `quality.png` | per camera pixel what was decoded (grey by confidence; black: not reached; magenta: clipped; blue: ambiguous; red: outliers) |
| `coding.json` | how the scan was coded: `coding`, `period`, `steps`, `gamma` and the projector's size |
| `frames/00.png` ... | the camera's pictures, with `frames: true` only (`frames_1/` ... for further `levels`), each folder with its own `coding.json` |

The reply has per projector the camera pixels decoded, the projector pixels measured, the bits
the camera resolves (`resolved_bits` of `bits`), the median margin of every bit's pattern
against its inverse, the latency, the frames that had to be taken again, the times, the
warnings and the notes. A camera that misses only the finest one or two bits gets a note, not a
warning: the map is then a projector pixel or a few coarse, usual when the camera sees the scene
coarser than the projector; more bits missing is a warning. `level` (1) lowers the lit stripes if the camera clips even with its exposure down;
`fill` and `options` are those of `scan.decode`.

Which bits a camera pixel resolves is judged around it (`options.window`, 7: a square of 15
camera pixels; 0 judges over the whole picture as before): a face the camera or the projector
sees at a grazing angle squeezes the stripes, so the finest bits the rest of the picture
resolves are noise there, and light the walls around throw back flattens a coarse one. Such
bits are still read but no longer make the pixel ambiguous. A neighbourhood that resolves more
than two bits fewer than the whole picture is judged by the picture's bits, so a shadow lit only
by light bouncing off the object casting it (which carries that object's coarse bits) stays
ambiguous. On a crate lid seen at a grazing angle this doubled the decoded share, at the same
accuracy. A dark face also falls under `min_contrast` (0.02 of full scale): at a dim `level`,
`"options": {"min_contrast": 0.01}` decodes it too.

**Two levels.** No single brightness suits a scene with white and dark surfaces: at full level
the camera clips on the white ones (magenta in `quality.png`), dimmed it loses the dark and
grazing ones. `"levels": [1, 0.4]` (instead of `level`, up to four) scans each projector once
per level and merges the decodes per camera pixel, the surer one winning; a clipped pixel is
not decoded, so the dim pass fills it. It costs a full scan per level. The scene colour is the
first level's. The reply lists per level the camera pixels it decoded, those taken from it and
those only it decoded (`levels`), and how far the levels' decodes lie apart where they overlap
(`apart_px`, projector pixels). On a scene of crates and a pumpkin, a full and a half-level scan
merged decoded 3 % more camera pixels than the full one alone; most of that where it clipped.

**Wrong decodes from bounced light.** In a niche of light surfaces, a bright pass decodes light
the walls throw on as if the projector lit those surfaces directly. The decoder fits the decode's
own epipolar geometry and drops pixels further than `options.epipolar` (4 projector pixels; 0
turns it off) from it; the reply's `off_geometry` counts them. Maps decoded before this check
keep their wrong pixels: decode the kept frames again.

**Finer than a pixel: `coding: gray_phase`, the default.** Plain Gray code places a camera
pixel to about one projector pixel. A camera that sees the projector coarser than its own pixels
loses the finest stripes to grey, and the map gets coarser still. So a scan stops the Gray code
at stripes 8 pixels wide and adds 8 sines across and 8 down, 16 projector pixels long
(`period`, `steps`). The camera sees those sines clearly, and their phase places a pixel to a
fraction of a projector pixel. A scan takes 54 pictures per projector at 1920 x 1080 instead of
46, about 3 s more per projector. On a real wall and the lid of a box, flat faces fitted 4 to 8
times closer than with plain Gray code (0.2 to 0.5 projector pixels instead of about 2). The
sines also showed a step of a few millimetres between the lid's panel and its rim, which plain
Gray code merged into one plane. On a synthetic scene of crates and a pumpkin, the median error
fell from 0.5 to 0.04 projector pixels.

Plain Gray code (`"coding": "gray"`) is for cameras that do not resolve the Gray code's stripes
down to 8 projector pixels: the decode warns then, since the sines land in the wrong period. A
longer `period` (32 or 64) is the other way out. Scans made with `tex.scan_pattern` by hand are
plain Gray code too. The sines are grey levels, so the projector's response bends them: `gamma`
(2.2) is that response, light = signal ^ gamma. Measure it or leave 2.2. On the synthetic scene,
a `gamma` of 1 for a projector of 2.2 changed nothing measurable with 8 steps; 4 steps
(`"steps": 4`, 46 pictures) are more sensitive to it. Camera pixels on the edge between a near
and a far surface get a position between the two. The reply's `sine_amplitude` says how clearly
the camera saw the sines, 0 to 1; under 0.3 is a warning (focus, or a longer `period`).

`scan.decode` of kept frames reads their coding from `coding.json` in the frames folder. A folder
without one (scans from before the record, photos taken by hand) decodes as plain Gray code when
it holds 46 pictures (at 1920 x 1080), as the default sines when it holds 54; otherwise give
`coding`, `period` and `steps`. The reply's `coding_from` says which: `recorded`, `picture count`
or `asked`.

The maps keep this precision on the GPU. `tex.scan` loads its map as 32-bit floats, and
`tex.image_file` does so for any file of 32-bit floats (the `.exr` maps the scan commands write).
In half floats, a position near the right edge of a 1920-pixel map would be off by up to half a
pixel. A 1920 x 1080 map takes 33 MB of video memory instead of 17 MB.

**Maps from other programs.** By default `tex.image_file` reads a file as a picture. 8- and
16-bit files count as sRGB. Colour is multiplied by alpha, except in EXR files: EXR stores colour
premultiplied already, so it comes in as stored. A PNG or TIFF map with alpha 0 in places
(positions, normals, a uv map from a renderer) loses its values there. Set `values` to `data`:
every channel comes in as stored, integers as n / 255 or n / 65535, alpha untouched. 16-bit
files then load as 32-bit floats too.

Kept frames of several levels merge again with `scan.decode` and a list:
`"frames": ["scan/proj_a/frames", "scan/proj_a/frames_1"]`.

Without a camera node (photos from another camera), the same files come from the pictures in a
folder: a `tex.scan_pattern` into the projector, stepped through its `pattern` 0, 1, 2, ...
(plain Gray code; `scan.patterns {"coding": "gray"}` lists them), one picture of each, then

    penumbra-cli ctl scan.decode '{"frames": "scan/a"}'

writes them into `scan/a/decoded/`. That folder is a scan like the ones `scan.capture` writes.

`proj_to_cam.exr` through `tex.image_file` into `tex.remap`'s `map`, with the camera's picture as
`in`: the camera's view in the projector's pixels.

## 2. Line projectors up: `scan.align`

Use `scan.align` when several projectors cover one flat surface. Feed the same content
into a separate `tex.mapper` for each projector. List the scans and their corresponding
mappers in the same order.

    penumbra-cli ctl scan.align '{"scans": ["scan/proj_a", "scan/proj_b"], "mappers": ["/map_a", "/map_b"]}'

The command fits a homography for each projector. This transformation maps camera pixels
to projector positions and locates each projector's frame in the camera image. The fit
excludes outliers. Check `error_px` to see how closely it matches the measurements.

The content occupies a rectangle in the camera image, so aim the camera roughly square-on
at the surface.

- For side-by-side projectors, the rectangle spans the full width of the frames. Its top
  is the lowest top edge and its bottom is the highest bottom edge.
- For projectors stacked vertically, set `layout` to `column`. The rectangle spans the
  full height between the innermost left and right edges.

Each mapper gets the part of the rectangle its projector covers (`region`), the four
corner positions (`corner_tl` through `corner_bl`) and `fit` set to `stretch`. You can
undo these changes in one step. Match the content's aspect ratio to the reported `aspect`
(in camera pixels) to avoid distortion. The mappers blend overlapping areas with soft edges.

A curved surface only approximately fits a homography. A warning reports the median error.
If the frames share no rectangle, the error lists each frame and its fit error.
The camera image may be rotated by a quarter turn, upside down or mirrored (`camera_turned`
reports the orientation). The projectors must share an orientation.

Set `apply: false` or omit `mappers` to inspect the report without changing the network.
Any existing mesh warp still affects the aligned image. The command warns you about it.

`scan.content_corners` goes the other way. From the same scans and mappers it tells where the
camera sees the four corners of the content. A camera can then find things on the surface in the
content's coordinates. See [Tracking](tracking.md#blobs-in-the-coordinates-of-your-content).

## 3. Objects: `scan.objects`

Run `scan.capture` twice for each projector. First scan the empty wall with `"out": "wall"`
to create the **reference**. Then put the objects in place and scan again using the default
`scan` folder. Keep the camera and projectors fixed between scans.

    penumbra-cli ctl scan.objects '{"projectors": [
        {"reference": "wall/proj_a", "scan": "scan/proj_a"},
        {"reference": "wall/proj_b", "scan": "scan/proj_b"}]}'

The camera and projector view the scene from different positions. When a projector pixel
hits an object closer than the wall, its position in the camera image shifts. This is
parallax. On the wall, noise causes shifts of a few pixels. On objects the shift can be
tens or hundreds of pixels.

- `threshold` sets the minimum shift for including a pixel in the silhouette (default 25
  camera pixels). The command removes pieces smaller than `min_area`, by default 1/256
  of the projector's pixel count.
- `split` separates objects at different depths. Where parallax changes by more than
  2 camera pixels per projector pixel by default, the command cuts the silhouette and
  then extends each part back over the cut.
- Near the edge (`rim`, 25 projector pixels), the command discards interpolated pixels
  with no measurement within `unmeasured` (4 projector pixels). Otherwise the light
  might hit the wall behind the object or a surface too dark to decode.

Parts of different projectors that cover the same camera pixels, or that continue each other
past a projector's frame edge, are one object. Objects are numbered by their height in the
camera picture, top first, so object 1 is the same thing in every projector.

Written into `out` (default `objects/`), `N` the projector's place in the list:

| file | what |
|---|---|
| `labels_N.png` | 8-bit, projector size: 0 background, `k` object `k` |
| `parts_N.png` | the same to look at: objects in colour, cuts darker, dropped pixels dark red |
| `objects_camera.png` | 8-bit, camera size: the objects in the camera's picture, every labelled projector pixel (shrunk by `erode`, 2 projector pixels, since silhouette edges are half wall) carried over and closed |
| `objects_camera_view.png` | the same to look at |

The reply lists per object its pixels in each projector (an object seen by one projector only
is fine) and in the camera.

Limits: black or very dark surfaces do not decode, so they are neither found nor lit. Faces of
one object at an angle to each other usually stay one part.

## 4. Relief: `scan.relief`

If a mostly flat relief panel fills most of each projector's frame, scan it once per
projector. You can leave the panel in place throughout.

    penumbra-cli ctl scan.relief '{"scans": ["scan/proj_a", "scan/proj_b"]}'

The height map measures parallax in **camera pixels**. The same physical height produces
more parallax on the near side of the panel, so there is no single conversion factor to
millimetres. A broad curve such as a dome can look flatter because the fitted plane
accounts for some of the curve as well as the tilt of the panel.

For each projector, the command fits a homography from projector to camera pixels using
Cauchy reweighting. This predicts where each pixel would appear on a flat panel. A raised
feature shifts the pixel along the direction between camera and projector. That shift
is the height measurement.

The wall or floor around the panel could tilt the fitted plane. To isolate the panel,
the command fills gaps in the residuals from the nearest measurement and applies a median
filter. A change greater than `jump` (4 camera pixels per projector pixel) marks a surface
boundary. The largest piece is the panel. The command refits the plane twice using just
that piece. Where shadows or limited camera resolution leave gaps in the measurements,
heights come from neighbouring pixels in projector coordinates.

The light mask is the panel with its holes filled, so unmeasured self-shadows inside stay lit.
Pixels without a measurement are lit only inside the outline of the measured panel pixels:
in notches and gaps of that outline up to about twice `reach` wide (projector pixels, 60).
Nothing past the outline is lit. There the scan knows nothing: a strip along the panel's edge
the camera could not decode looks the same as wall or floor beside the panel. An unmeasured
pixel in a notch is also tested: where the plane and its filled height put its light
in the camera's picture, does the camera see another projector pixel there? Then the panel's
edge stands in front of that spot and the pixel's light lands on the wall behind it, so it stays
dark. Raise `reach` if dark gaps stay along the panel's edge. A strip along the edge that was
not decoded at all stays dark whatever `reach` is; scan again with more light there. Also left out is light the plane predicts outside the camera's picture (never seen); the
mask is then shrunk by `erode` (projector pixels, 4) so nothing spills onto the wall.

**Sign.** The scan does not tell near from far: the same data comes from a mirrored depth with
the camera on the projector's other side. `sign` `"auto"` (the default) is a heuristic: measured
pixels well outside the panel are taken as the wall behind it, so heights grow away from them;
with no wall in view, the heights are taken as skewed upwards (narrow peaks over a broad base).
Check the result by eye. `1` and `-1` fix the sign to the camera's axes instead; the reply's
`sign.as_param` says which of the two a run found, so once it is right it can be pinned while
camera and projectors stay put. The sign applies to the first projector; the others follow it
through the overlap.

**Several projectors.** Each projector's heights are in its own units (its baseline to the
camera differs). They are brought to the first one's over the camera pixels both light inside
their masks, by a line fit with matched standard deviations (`scale` `"symmetric"`, the default;
`"least_squares"` regresses on the other projector), outliers trimmed. The reply gives the
scale, offset, both slopes, the overlap in camera pixels and the correlation. One scale per
projector is an approximation: across a wide field the parallax per millimetre varies, so a
projector whose area lies mostly far from the overlap can still be off by tens of percent.

Written into `out` (default `relief/`), `N` the projector's place in the list:

| file | what |
|---|---|
| `height_N.exr` | projector size, float: the height, 0 to 1 over the 1st to 99.5th percentile of all lit pixels (clamped), in red, green and blue |
| `mask_N.png` | 8-bit, projector size: 255 where the projector lights the relief, 0 elsewhere; also a mask for `scan.blend` |
| `height_camera.exr` | camera size: the same heights as the camera sees them, alpha 0 where no projector lights the relief |
| `relief_view.png` | the same to look at, grey by height, black where unknown (also camera pixels no scan decoded) |

The reply has per projector the fit's error, the panel (pixels, share of the measured ones),
the relief area, its own height range, how the sign was found and the scale to the first; the
heights' raw range (`range`, camera pixels of parallax in the first projector's units) and the
warnings.

**Content on the relief** stays in the network, per projector:

1. `tex.image_file` of `relief/height_N.exr`.
2. Colours by height: `tex.lookup` with the height as `in` and a `tex.ramp` (horizontal, the
   colours as `keys`, e.g. blue, greens, browns, white for hypsometric tints) as `lut`.
3. Contour lines: `tex.contour` of the same height map, `interval` 0.05 (twenty steps over the
   range), `mode` alpha, `color` dark; `tex.composite` (over) lays them onto the colours. The
   lines keep their width on steep and flat parts, and a valley clipped at 0 gets no outline.
   A measured map is noisy (scan residuals, tile edges) and the lines wobble and break into
   small islands; `smooth` blurs the height inside the node before the lines are found, while
   the colours stay sharp. A 960 x 540 map wants about 4, a full-resolution scan
   about 10, and thick lines need it most: without smoothing their edges follow the
   noise and plateau pixels punch holes into them.
4. `tex.composite` multiply with `tex.image_file` of `relief/mask_N.png` (or run `scan.blend` with
   `"masks": ["relief/mask_0.png", ...]` and multiply by its `weight_N.png` instead, where the
   projectors overlap).
5. Into the projector's `out.projector`.

Because the heights are per projector and in shared units, the same ramp gives the same colour
at the same height in every projector.

## 5. Faces and objects: `scan.scene`

Use `scan.scene` for a mix of flat faces and curved objects, such as crates and a pumpkin
on a floor in front of a wall. One scan per projector is enough.

    penumbra-cli ctl scan.scene '{"scans": ["scan/proj_a", "scan/proj_b"]}'

A homography describes how projector pixels on a plane map to camera pixels. Two crate
lids at the same height may fit the same plane. If their pixels form separate patches,
the command reports two faces. The `group` field shows which faces share a fit.

For each projector, the command searches for planes with RANSAC. It proposes a fit from
four nearby measured pixels and refines the best proposal using all pixels within
`tolerance` (2 camera pixels). It removes the matching pixels and repeats the search
until the best remaining fit contains no face large enough to meet `min_plane`
(0.002 of all measured pixels).

A second pass uses 2.5 times the tolerance on the remaining pixels. This helps with glossy
lids, surfaces seen at a shallow angle and light reflected from nearby walls. Their median
error can be 1 to 2.5 pixels compared with 0.6 on easier surfaces.

A patch of a curved surface can be flat within the tolerance. Such a patch is dropped when a
smooth bowl explains its error better than the decode's noise does (`bend` in the reply: the
bowl's share of the error, its RMS and its `bow_px`, how far it bends over 100 projector
pixels along the patch's longest extent): when the bowl's RMS is above 0.3 camera pixels and
either its share is above 0.5 or it bows more than 5 pixels over 100, or when the bowl's RMS
alone is above 0.3 times the pass's tolerance. The bow counts only along the patch: across a
strip a few pixels wide the bowl follows the decode's noise, so a crate's lid seen at a grazing
angle (which falls apart into long strips and may sag a few pixels under what stands on it),
the posts and the rims of a crate stay faces, while a patch of a pumpkin is about as long as it
is wide. A patch is also dropped when the surface round it goes on bending the way its bowl
does: a flat face ends at a crease, a step or a rim, the pot or the pumpkin it was cut from
carries on. Narrow strips of cylinders and cones can still pass for faces. Where two faces
meet, each pixel goes to the one that fits it better.

What fits no face is an object, except surface detail: measured pixels near a face that lie
within 6 tolerances of its plane are the face's rims, ribs or noise (a Euro crate's walls are
full of them) and stay out of the objects. The rest is closed, its holes filled (never with a
face), pieces smaller than `min_object` (projector pixels, 1/256 of the projector) dropped.
Where the projectors disagree, a face wins: an object of one projector that lies mostly on
another projector's faces in the camera picture is dropped (`objects_on_faces` in the reply
per projector). Faces and objects are numbered alike in
every projector, top of the camera picture first: `planes_N.png` and `labels_N.png` per
projector (8-bit; `labels_N.png` as `scan.objects` writes it, for `scan.blend`'s masks and
`shapes.trace`), `planes_camera.png` and `objects_camera.png` in the camera's picture,
`scene_N.png` and `scene_view.png` to look at (faces in flat colours, objects white). Two
projectors that do not overlap on a face (a wall, the left half lit by one, the right by the
other) give it two numbers.

**Support and height.** The face right below the objects in the camera picture is the support
(`support` names another): per column of an object's lower edge the first face below it within
a twelfth of the picture's height (under a pumpkin the camera sees a band nothing measures, its
underside and its shadow), the face most columns name. The objects' height is their residual against the support's
homography, as `scan.relief` measures it against its panel: `height_N.exr`, `mask_N.png` and
`height_camera.exr`, in the first projector's units. Its sign comes from the faces the camera
sees below the support (a crate's front, the floor in front of it), which lie under the
support's plane while the objects stand on it; `sign` pins it as for `scan.relief`.

**Rectifying a face.** A face that is a rectangle of known aspect (a crate's top is 60 x 40, its
front 60 x its height) can get its own coordinates, for content in true proportions such as
tiles: `rectify` lists the faces and their aspect, `[{"plane": 7, "aspect": [60, 31]}]`;
without it the support is rectified as 60 x 40. The face's border in the camera picture,
without the part along an object, is fitted by four straight lines, so an edge hidden under an
object is completed from its visible parts; the lines' crossings are the corners, the far left
one first. A face whose edge is hidden by another face in front (not by an object) gets that
face's edge instead; then give its four corners in camera pixels with `corners`. Per rectified
face K: `uv_K_N.exr` per projector (red and green the face's u along the outline's first edge
and v along its last, 0 to 1) and `uv_K_camera.exr`. Both cover the whole outline, and their
blue tells what each pixel shows: 1 the face, 0.5 an object standing on it, 0.25 another face,
-1 outside the outline. Pixels inside the outline that nothing measured (a dark or glossy part
of the face, a band in an object's shadow) and the face's rims and ribs count as the face, so
content fills the face and not just the pixels that decoded; mask by blue above 0.9 to keep it
off the objects. `scene_view.png` draws the outline and a grid of true squares over it, to
check by eye. Into a `tex.shader`, `u *
aspect[0]` and `v * aspect[1]` are the face's own units.

A face that is not quite flat (a crate's lid sagging under the pumpkin on it, a warped board)
is mapped with a smooth correction on top of its plane: per projector, a quadratic fitted to
every measured pixel inside the outline within a few pixels of the plane, kept when it fits
clearly better and stays small over the whole face (the reply's `projector_fit`: pixels, the
median error with the plane alone and corrected, the correction's size). At a grazing angle a
camera pixel spans centimetres of the face, so without it tiles drawn per projector land a
centimetre or more off and the two projectors' tiles drift apart.

**A face given by its corners.** Such a lid also fails the face search itself: no plane holds it
within the tolerance, it falls apart into patches that each look curved, and its pixels end up
in the object standing on it. Give its four corners without a `plane`,
`[{"aspect": [60, 40], "corners": [[653, 551], [1148, 617], [1090, 742], [505, 663]]}]`, and
the face is claimed: in each projector the plane most of the measured pixels inside the corners
lie on (scored by how much of the quad its pixels cover, so a dense patch of the object in
front does not win), grown with its bend, takes every pixel inside that fits it, from the faces
and objects they were given to; the other projectors search where the first found it. Where the
lid sinks further right round the object's foot than its bend follows, those pixels miss the
plane on the side away from the object (the object stands on the near side, nothing in front of
the face can lie beyond it), so the object's pixels that lie up to 15 tolerances beyond the
face join it too (only the object's: the rim along the lid's edge lies beyond it as well); the
object then ends at its own outline instead of a band of lid below it. It gets a number of its own like any face, and
`"support": "rectified"` makes it the support.

**Objects where projectors disagree.** An object pixel of one projector is taken out of the
objects where another projector measures that camera pixel but sees no object there: a face one
projector sees at a grazing angle, or the seams between faces, would otherwise join the object.
`carved_px` in the reply counts the pixels taken out. A sagging lid that every projector sees
as part of the object still needs its corners. In `objects_camera.png` stray projector pixels
are left out (fewer than six of the object's pixels within 4 camera pixels): where an object
hides something, its edge pixels carry positions filled in between it and the background and
would otherwise add a ragged fringe.

**Faces where projectors disagree.** A projector that reaches a wall only with the edge of its
picture often meets it at a grazing angle. Few of its pixels fall on the wall there, so it fits
the strip it lights loosely: the strip becomes a face of its own, or joins a post or the floor
next to it. The other projector, facing the wall, sees the strip as part of the wall. Where two
projectors see different faces on the same camera pixels, the face of the projector that spreads
more of its pixels over each camera pixel there wins: the other projector's pixels in that piece
take its face, when it samples at least 1.2 times as finely over the piece (pieces of 200
projector pixels or more). Both projectors then light the strip with the wall's content, and the
strip shows no seam where their pictures overlap. `handed_over_px` in the reply counts, per
projector, the pixels that changed face.

**One flat face found as two.** The decode bends a crate's front a little, so the search can
fit it as two planes side by side, with a ragged border between them. Two faces next to each
other are joined into one when each face's plane puts the other face's pixels, by the median,
within the tolerance of where the camera saw them. Both ways must hold. A post the projector
sees edge on fits the plane of the front beside it, but the post's own plane, carried over the
front, misses the front, so the post stays a face of its own. `joined_planes` in the reply
counts, per projector, the faces joined into others.

**Straight borders.** The faces' borders as measured are as ragged as the decode along them.
Where a border is a line, `planes_camera.png` and `planes_N.png` get the line instead: each
border between two labels (cut where three meet) is fitted once for both sides, split into
straight runs with corners where it bends. Between two faces that meet at a crease, also across
a narrow seam the decode left dark, the line is where their planes cross, as every projector
seeing both faces sends them, when the measured border lies on it; on the scans of crates at
hand this holds rarely (the planes, fitted to thousands of pixels, still place their common edge
a few pixels off the measured one, and the goodness test then takes the fitted line). A run is
straight when it is at least `straight_length` long (pixels, 16), nine tenths of the measured
border lie within `straight_tolerance` of its line (pixels, 2) and it does not bow away from the
line by half that: a curve (a pumpkin, a pot, a patch of a relief) keeps its measured raster, so
do borders along objects (`objects_camera.png` and `labels_N.png` are never changed) and along
the picture's frame. On the crate scans about half of the faces' border length came out
straight. `planes_camera_measured.png` keeps the faces as measured; `"straight": false` writes
the measured ones into `planes_camera.png` too. The reply's `borders` (and per projector) says
how many borders there were, the share of their length that became straight (`straight_share`)
and on planes' meeting lines (`planes_share`), the straight runs' goodness (the 90th percentile
distance of the measured border from its line and the bow, `p90_px` and `bow_px`) and the pixels
that changed; `scene_view.png` draws the straight runs (fitted cyan, meeting lines yellow).

Everything the reply holds is also written to `scene.json`.

**Plane data per face.** `scene.json` holds what content needs to place itself on a face without
a new computation. Its `coordinates` entry names the frames.

- `planes[].projector_to_camera`, one per projector: the face's plane fit, a homography from the
  projector's pixels to the camera's. `camera_to_projector` goes back. `null` where a projector
  does not see the face.
- `rectified[].camera_to_uv`, `uv_to_camera`, `projector_to_uv`, `uv_to_projector`: between the
  pixels and the face's own u and v (0 to 1 along its outline's first and last edge).
- `rectified[].normal.camera`: the face's direction as a unit vector in the camera's frame (x
  right, y down, z away from the camera), turned to the camera. A crate's top seen from above
  reads about `[0, -0.96, -0.29]`.

A homography is three rows of three numbers. It takes the pixel (x, y) to ((a x + b y + c) / w,
(d x + e y + f) / w) with w = g x + h y + i. Pixels count from the top left corner, a pixel's
centre at +0.5.

The normal needs the camera's focal length in pixels. Give it with `focal` when it is known.
Without it, the rectified faces' corners tell it: a face seen at an angle from the side by its
corners alone, a face the camera only tilts down at by its corners and its aspect. Else it is
assumed 1.5 times the picture's width. `normal.focal_from` says which, `focal_px` the value. The
normal is right only when the outline is a rectangle on the real face. Faces that are not
rectified get no normal: without the camera's and the projectors' lenses a plane fit alone does
not tell one.

**Trying it without a scan.** `scan.synthetic` writes the scans of a made-up room, ray cast,
in the same files `scan.decode` writes: by default a landscape of five Euro crates with a
ribbed pumpkin on one of them, two full HD projectors left and right of a full HD camera, and
decode noise like a real scan's (plane fits off by about 0.7 camera pixels, median). Each scan
folder also gets `photo.png`, the camera's picture of the room lit white by that projector, for
previews in camera space. Then `scan.scene` on its folders gives what a real scan of such a
landscape would, so the content after it can be built before the real scan exists:

    penumbra-cli ctl scan.synthetic '{"out": "synthetic"}'
    penumbra-cli ctl scan.scene '{"scans": ["synthetic/a", "synthetic/b"], "out": "scene"}'

### 5.1 Regions: `scan.regions`

A crate front may need a single video even though the scan detects several faces. On a
Euro crate, the ribs protrude a centimetre or two and form a separate plane. A slightly
bulging panel can also split into two faces with an uneven boundary. Group the faces
into a **region** to give the whole front a clean outline and a single piece of content.
Leave areas such as the floor out of the region to keep them dark.

The scan alone can't reliably distinguish a groove between ribs from the seam between
two crates whose fronts lie in the same plane. Specify a few pixels in the camera image
to tell `scan.regions` which faces belong together.

    penumbra-cli ctl scan.regions '{"scene": "scene", "edit": [{"op": "merge",
        "at": [[300, 600], [280, 520], [160, 600]], "name": "left crate"}]}'

**The grouping** is a list of regions, each a set of seed pixels in the camera picture, an
optional name and an optional `enabled`. The face under a seed (or the nearest one within
`reach`, 12 camera pixels) belongs to the region; a face goes to the first region that names it.
Faces under no seed are regions of their own. Seeds rather than face numbers, because face
numbers change with every rescan while a pixel keeps showing the same crate as long as the
camera and the crates stay. The grouping lives in a file, `regions.json` in the scene folder
(`file` names another), so it survives a rescan and `scan.scene` running again:

    {"regions": [
      {"name": "left crate", "seeds": [[300, 600], [280, 520], [160, 600]]},
      {"name": "post between the crates", "seeds": [[1163, 526]], "enabled": false}
    ]}

`regions` in the params replaces the file's list; `edit` changes it, one step after the other,
and the file is written back. The steps, all by camera pixel:

| step | what |
|---|---|
| `{"op": "merge", "at": [[x, y], ...], "name"?}` | the faces under the points, and every region they are already in, become one region |
| `{"op": "split", "at": [x, y]}` | the face under the point leaves its region and is a region of its own again |
| `{"op": "disable", "at": [x, y]}` | the region under the point is off (nothing in the label pictures) |
| `{"op": "enable", "at": [x, y]}` | it is on, also when it lies on the floor |
| `{"op": "auto", "at": [x, y]}` | back to the default: on, unless it lies on the floor |
| `{"op": "name", "at": [x, y], "name": "..."}` | names it |
| `{"op": "clear"}` | forgets the whole grouping |

An editor that lets someone click faces needs nothing but this command: a click is a camera
pixel, the reply lists every region with its faces, seeds, size and kind, and every face with
`at`, a pixel well inside it.

**In the viewer.** Load `regions_camera.png` from the scene folder into a `tex.image_file` (it can
be named before it exists) and select it: the viewer shows the camera picture of the scan with
every face in the colour of its region (neighbouring regions never share one), dark lines
between regions, faint ones between a region's faces, regions that are off striped grey with
"off" on them, the names on the regions, and the suggestions as dashed lines with a `+` in the
middle. Opening it reads the last reply when nothing changed since, else runs `scan.regions`
once.

| on the picture | what |
|---|---|
| click a face | selects it (its edge turns white); a click beside every face forgets the selection |
| Shift or Ctrl + click | adds the face to the selection or takes it away |
| M | merge: the selected faces' regions become one |
| S | split: the selected faces leave their regions, each a region of its own again |
| D | off, or on again when everything selected is off |
| A | back to the default (on, unless on the floor) |
| click a `+` | confirms the suggestion: merges the strip into the panel beside it |
| Esc | forgets the selection |
| Ctrl+Z, Ctrl+Y | undo, redo of the region changes |
| wheel, right or middle drag | zoom, pan |

The block under the picture has the same as icons, a dropdown that selects a whole region, and a
name field for the one region the selection is in (Enter names it). Every change is one
`scan.regions` call with the clicked faces' pixels (a second or two; the line under the picture
says `working...`, changes made meanwhile follow in one call), so `regions.json`, the label
pictures and the reply are rewritten and every `tex.image_file` showing them reloads. The
options the command ran with last (`seam`, `smooth`, ...) are kept. Undo and redo send the
grouping as it was (`regions`); they work while the pointer is over the picture and only for the
changes made since the editor opened, since the grouping is a file beside the scan, not part of
the project's history.

**The floor** is switched off by default. Against the support (the face the objects stand on),
every other face's plane shows how it lies: faces parallel to the support meet it only at the
horizon, faces that are not meet it in a line that runs between or across them (a crate's front
meets its lid along their shared edge). The floor is the lowest large face in the camera picture
below the support that lies parallel to it; faces on its plane are `floor`, other faces parallel
to it `level` (the support, other tops), the rest `upright`. A region is the kind most of its
pixels are. Without a support in `scene.json` nothing is classed and the floor stays on; `enable`
switches a floor region on, `disable` switches anything off.

**Cleaning**, per region in the camera picture: the seams between its faces up to about twice
`seam` wide (camera pixels, 10) are closed with pixels nothing measured, holes filled the same
way, the edge smoothed (`smooth`, a Gaussian of 2.5 pixels). Then, with `straight` (on by
default), four straight lines are fitted to the region's border (along an object standing in
front the border is left out, notches such as a crate's handle recess are closed first); where
the quadrilateral fits (at most 4 % of the region outside it, at most 4 % of it on other faces,
three quarters of it filled), it replaces the region, and the reply lists its corners. Regions
that are no quadrilateral (a front half hidden behind another crate, one cut by the picture's
frame) get straight borders where a line fits them, as `scan.scene` does for faces (between two
regions on the line their planes meet in where it fits), and keep their cleaned raster elsewhere. Objects always stay out, and where two regions claim a pixel
the one whose own face lies nearest gets it. Each projector's regions are the camera regions it
lights: per projector pixel the region of the camera pixel it lands on (pixels the decode only
filled in count where they continue the region of the nearest measured pixel), gaps of a few
pixels closed.

**Suggestions:** thin faces (rib strips, rims; at most 20 camera pixels across) that touch a
larger face across a narrow seam and lie on its plane within 3 camera pixels are listed in the
reply as `suggestions` (both faces, a pixel inside each). They are never applied: a person
confirms them with a `merge`.

Written into `out` (default: the scene folder):

| file | what |
|---|---|
| `regions_camera.png` | 8-bit, camera size: 0 none or off, enabled regions numbered top of the picture first. In place of `planes_camera.png` |
| `regions_N.png` | the same per projector, projector size. In place of `planes_N.png` |
| `regions_view.png` | to look at: regions in colour with dark borders, faces that are off striped grey, objects white, the grouping's seeds as dots |
| `regions_reply.json` | the reply (with `borders` as in `scan.scene`): per region its number, name, faces, seeds, kind, size, straight corners and per projector the plane through its faces (`projector_to_camera`, a homography, and the worst median error of a face against it); the regions that are off and why; every face with its region, kind, height (support 1, floor 0) and a pixel inside it; the suggestions; the grouping as used |
| `regions.json` | the grouping (in the scene folder or `file`), written when `regions` or `edit` changed it |

Content made for `planes_camera.png` takes `regions_camera.png` as it is: the same 8-bit
labels, one per crate front instead of one per strip. The region numbers change when the
grouping does (they are counted top of the picture first), so content that picks single regions
should pick them by name or seed from the reply, not by number.

### 5.2 Things that are not flat

`scan.scene` sorts a scene into flat faces and everything else. A pumpkin, a hanging cloth or a
crumpled sheet of paper fit no plane, so they come out as objects, or as many small faces.

**What works anyway.** The scan measures every pixel, flat or not. Content drawn in the camera's
picture and remapped through `proj_to_cam_smooth_N.exr` ([section 7](#7-the-network)) lands on
the folds of a cloth or the ribs of a pumpkin as it lands on a crate. `objects_camera.png` and
`labels_N.png` cut it to the object's outline. The library's effects [for round
objects](../library/README.md#on-a-round-object) (relight, contours, a lamp going round) work
this way.

**What to expect.**

- **No true proportions.** Rectified coordinates and undistorted templates need a face with four
  edges. A curved thing gets neither. A template made for it shows it as the camera sees it.
- **Heights against the face below.** `height_N.exr` measures an object against the support,
  the face right below it in the camera's picture. For a pumpkin on a crate that is its height
  above the lid. For a cloth hanging in front of a wall it is measured against the floor, and
  means little. With no face below the objects at all there are no heights, and the reply warns.
- **Strips along folds.** A cloth with vertical folds can fall apart into a row of narrow
  faces: along a fold it is straight, and the test for curved patches looks along a patch's
  longest extent. Merge the strips into one region in the region editor ([5.1](#51-regions-scanregions)):
  click one, Shift+click the others, M.
- **The shape at scan time.** The maps hold for the scene as it was scanned. A cloth that sways
  in a draught or is hung again needs a new scan, and so does a pumpkin that was turned.
- **Hidden folds.** Parts the camera does not see are not decoded, parts no projector reaches stay
  dark. A second projector from another side reaches some of them.

**What to do instead.** For a cloth that fills most of a projector's frame, try `scan.relief`
([section 4](#4-relief-scanrelief)): it takes the cloth as one surface and its folds as
heights, with no wall or floor needed below it. For content per piece of cloth, a region of
merged strips works with `tex.face_content` ([section 8](#8-content-delivered-per-face)),
framed as the camera sees it.

## 6. Blend: `scan.blend`

Where two projectors illuminate the same spot, the image can look twice as bright.
If the images don't line up, you may also see double edges. `scan.blend` assigns each
projector a weight so that the weights at each camera pixel sum to 1. The report shows
how closely the result meets that target.

Inside a mask, a projector has weight 1 wherever it is the only one covering a pixel.
Where two projectors overlap, the weight is `d_self / (d_self + d_other)`. Each `d` is
the distance to that projector's frame edge, capped at `ramp` (200 projector pixels).
This fades each image towards its own edge. The command smooths the weights with `blur`
(default 3). The weight outside the mask is 0.

    penumbra-cli ctl scan.blend '{"scans": ["scan/proj_a", "scan/proj_b"],
        "masks": ["objects/labels_0.png", "objects/labels_1.png"]}'

`masks` is optional (one file or `null` per scan); without it the whole frame counts.
`"into_scans": true` writes `weight.png`, `detail.png` and `proj_to_cam_smooth.exr` into each scan's own
folder instead (where a `tex.scan` reads them). Also
written per projector is `proj_to_cam_smooth_N.exr`: the camera is usually coarser than the
projector, so only some projector pixels have a measured camera position and content remapped
through the raw map has jagged edges. The smoothed map averages the measured positions with a
Gaussian (`sigma`, 6 projector pixels) within each object (or the decoded area without masks).

Without the command line: Helpers window, **Blend and match**. It lists the scans in the
project, each with a checkbox, and blends the checked ones with **Blend** (see
[the Helpers window](helpers.md#blend-and-match)).

Written into `out` (default `objects/`):

| file | what |
|---|---|
| `weight_N.png` | 16-bit, projector size; stored sRGB-encoded so that `tex.image_file` gives back the weight itself |
| `detail_N.png` | the same format: the detail weight, 1 where this projector draws the small features, 0 where another does (see below) |
| `proj_to_cam_smooth_N.exr` | the projector's `proj_to_cam` map, smoothed |

### Small features from one projector

Two projectors never agree to the pixel: the scan is off by a pixel or two here and there, a
projector's lens creeps. A cross-fade hides that for large areas, but a thin line, an outline
or text shows up twice in the overlap, slightly apart. `detail_N.png` says, per projector
pixel, which projector draws the small features: of the projectors that light that camera
pixel, the one whose pixel covers the least of the camera's picture there (the sharpest, from
the nearer or longer-throw projector, or the one looking straighter at the surface); a
projector within 16 pixels of its frame edge only where every other one is too; when the
projectors are alike, the lower number. The detail weights at a camera pixel add up to 1 like
the weights, but switch rather than fade, softened by `blur`.

`tex.blend_weight` in `detail` mode uses it: the picture is split at `size` pixels (8 by
default), the blurred picture is weighted by `weight_N.png`, the rest (picture minus blur) by
`detail_N.png`. Brightness still crosses over smoothly; lines and edges come from one
projector only. Light cannot be negative, so where a thin dark gap lies right beside something
bright, the other projectors' blurred share fills a faint halo into it. Pick `size` a little
above how far the projectors disagree; much larger only widens that halo.

## 7. The network

Create the content once in camera coordinates, then remap it for each projector.

1. `tex.shapes` with the camera's size as `width` and `height`; a `tex.image_file` of
   `objects/objects_camera.png` beside it, then
   `shapes.trace {"path": "/shapes", "from": "/objects_image", "labels": true, "live": true}`: one
   shape per object, in camera space. `live` connects the picture to the shapes' `trace` input
   and sets `trace_labels`, so the node traces by itself whenever the picture changes (a new scan)
   or the project opens, and nothing traced is stored in the project file. A script writing
   `project.ron` gets the same by writing that connection and those params:
   `"/shapes": (kind: "tex.shapes", params: {"width": 1920, "height": 1080, "trace_labels": true}, inputs: {"trace": "objects_image"})`.
   Without `live`, the outlines are written into the node's `shapes` text once, to edit by hand.
2. `tex.shape_content` from the shapes' `id` output: fill, pulse, chase or ripple per object.
   Because there is one set of shapes, ripples and chases run across all projectors as one.
   Or any effect of the [content library](../library/README.md) (edges, water, a lamp going
   round an object, tiles, ...): they take the scan's pictures and draw in the camera's
   picture too.
3. Per projector: `tex.remap` with the content as `in` and a `tex.image_file` of
   `objects/proj_to_cam_smooth_N.exr` as `map`, `extend` zero.
4. `tex.blend_weight`: the remap as `in`, a `tex.image_file` of `objects/weight_N.png` as
   `weight`. For content with thin lines, outlines or text, `mode` detail and a
   `tex.image_file` of `objects/detail_N.png` as `detail` (see "Small features from one
   projector" above). A `tex.composite` multiply with the weight as in1 does the same as
   `smooth` mode.
5. Into that projector's `out.projector`.

Then, optionally, even out each projector's light and the black around overlaps with
`projector.flatfield` and the same scan folders (see [Even light across a projector, and black in
overlaps](helpers.md#even-light-across-a-projector-and-black-in-overlaps)): it connects a gain map
and a black lift to each `out.projector`.

## 8. Content delivered per face

If you have a separate MP4 or ProRes clip for each surface, such as a crate front and its
lid, give the designer a template for each face. You can then project each finished clip
onto the matching face.

**The faces.** `scan.faces` lists the faces of a scene by the names the commands and the node
take. A region of `scan.regions` goes by its name ("pumpkin crate, lid"), or by `region 3`
when it has none. A face of `scan.scene` goes by `face 7`, or just `7`. Region names survive a
rescan; face numbers change with every one. A rectified face also gets its `normal`.

    penumbra-cli ctl scan.faces

**The templates.** `scan.face_template` writes one folder per face into `scene/faces/`. Without
`faces` it writes every region of some size, or every face when the scene has no regions:

    penumbra-cli ctl scan.face_template '{"faces": ["pumpkin crate, lid", 12], "size": 1920}'

| file | what |
|---|---|
| `template.png` | the frame to paint in: the camera's photo of the face, the area outside it dimmed, its edge yellow, objects in front of it hatched, a grid in true squares |
| `mask.png` | the same frame: white the face, grey an object in front of it, black not the face |
| `face.json` | name, `size` in pixels, `aspect`, and how the frame was found; `camera_to_uv` and `uv_to_camera`, per projector `projector_to_camera` and `projector_to_uv`, and for a rectified face its `normal`, all as in `scene.json` (see "Plane data per face") |
| `uv.png` | the face in the camera's picture (16-bit: red u, green v, blue 1 on the face), to preview a delivery on the photo in any tool that remaps by uv |
| `uv_camera.exr`, `uv_N.exr` | the maps `tex.face_content` reads |

`faces.json` in `scene/faces/` lists every face with a template, with its size and aspect.

**The frame.** A face that is a quadrilateral is rectified: the template shows the face as if
seen straight on, and a circle painted in it lands round on the real face when the aspect is
right. Its corners come from `scan.scene` (a face rectified there, the lid given by its
corners), from the straight corners `scan.regions` found, or from four edges fitted to its
border. Any other face (an L-shaped region, a front cut by another crate) is framed by its
bounding box in the camera's picture. Its template is then what the camera sees, perspective
included; `frame_note` in the reply says why. Give such a face its four corners in camera
pixels, far left first and clockwise, to rectify it anyway: `{"face": "left crate", "corners":
[[x, y], ...]}`.

**The aspect.** A face whose size is known should get it: `{"face": "pumpkin crate, lid",
"aspect": [60, 40]}`. Without it the aspect is estimated from the perspective of the corners.
That needs the camera's focal length, which the corners tell only when the camera sees the face
at an angle from the side. Faces seen square on (the camera only tilted down at them) take the
focal length the other faces of the same call told, else 1.5 times the picture's width;
`focal` (pixels) gives it. `aspect_from` in the reply says which happened. A wrong aspect only
stretches the template; the node still fills the face.

**On the face: `tex.face_content`.** The delivered picture or clip (`tex.image_file`,
`tex.video_file`) goes into its input. Pick the face from the menu (`...`) beside `face`: it
lists the regions, the faces of `scan.scene` in a submenu, and makes a missing template on the
spot. Out comes the picture on the face and transparent elsewhere:

- `projector` camera: in the camera's picture. Lay it over other content made there with
  `tex.composite`, then on to each projector as in [The network](#7-the-network).
- `projector` 0, 1, ...: straight in that projector's pixels, numbered as `scan.scene`'s
  `scans`. Sharper, since the clip is sampled once. Then `tex.blend_weight` with that
  projector's weight, as for any content.

`fit` stretch fills the face exactly; contain and cover keep the clip undistorted at the
template's aspect. `objects` on also draws over objects standing in front of the face. A clip
that should restart on a cue is a `tex.video_file` with `restart`, see [Video clips on
cue](concepts.md#video-clips-on-cue).

After a rescan, run `scan.face_template` again: the maps follow the new scan, the nodes reload
them, and the delivered clips stay as they are.

## A relief from scan to picture

This example starts with an empty project and lights a relief with two projectors, one
above the other. Follow the steps in order at the installation. Each step uses either
a [command](control.md) or a button.

**0. A project.**

    penumbra-cli ctl project.new '{"dir": "D:/shows/relief"}'

**1. Projectors and camera.** One `out.projector` per projector, its `display` from
`output.list`, and a `tex.video_in` for the camera:

    penumbra-cli ctl output.list
    penumbra-cli ctl node.create '{"path": "/proj_a", "kind": "out.projector", "params": {"display": "EPSON PJ [SECA514] @ target 168196"}}'
    penumbra-cli ctl node.create '{"path": "/proj_b", "kind": "out.projector", "params": {"display": "EPSON PJ [SECA519] @ target 168194"}}'
    penumbra-cli ctl node.create '{"path": "/cam", "kind": "tex.video_in", "params": {"device": "Cam Link"}}'

Fix the camera's exposure, white balance and focus on the camera itself.

**2. Scan.** One `tex.scan` per projector, naming projector and camera:

    penumbra-cli ctl node.create '{"path": "/scan_a", "kind": "tex.scan", "params": {"projector": "/proj_a", "camera": "/cam"}}'
    penumbra-cli ctl node.create '{"path": "/scan_b", "kind": "tex.scan", "params": {"projector": "/proj_b", "camera": "/cam"}}'

Room dark, then the **scan** button in either node's param panel, or

    penumbra-cli ctl scan.run '{"wait": true}'

Both projectors are scanned into `scan/proj_a` and `scan/proj_b`, about 20 s each. (With
`tex.mapper`s named in the nodes, the run also lines the projectors up for flat content,
`scan.align`; a relief does not need that.)

**3. Heights and masks.**

    penumbra-cli ctl scan.relief '{"scans": ["scan/proj_a", "scan/proj_b"]}'

writes `relief/height_0.exr`, `height_1.exr`, the masks and `relief/relief_view.png`. Look at
the view: valleys dark, peaks bright. If it is the wrong way round, run it again with
`"sign": -1` (or `1`, the opposite of the `sign.as_param` the reply gave).

**4. Blend weights** where both projectors reach, inside the masks:

    penumbra-cli ctl scan.blend '{"scans": ["scan/proj_a", "scan/proj_b"], "masks": ["relief/mask_0.png", "relief/mask_1.png"], "out": "relief"}'

writes `relief/weight_0.png` and `weight_1.png`. After a new scan, run steps 3 and 4 again: the
`tex.image_file` nodes of step 6 reload the files.

**5. Colour (optional).** Make the projectors look alike, then even out the colour across each
(on a relief only the colour: its shading would be taken for a hot spot):

    penumbra-cli ctl projector.match '{"camera": "/cam", "projectors": ["/proj_a", "/proj_b"]}'
    penumbra-cli ctl projector.flatfield '{"camera": "/cam", "projectors": ["/proj_a", "/proj_b"], "scans": ["scan/proj_a", "scan/proj_b"], "even": "colour"}'

`projector.flatfield` connects a gain map and a black lift to each `out.projector`.

**6. Content.** The base for projector A (B the same with `_b`, `height_1`, `weight_1`):

    penumbra-cli ctl node.batch '{"ops": [
      {"op": "create", "path": "/land_keys", "kind": "tex.ramp", "params": {"width": 256, "height": 1, "keep_size": true,
        "keys": "0 0.02 0.16 0.03\n0.3 0.188 0.402 0.061\n0.55 0.578 0.456 0.102\n0.75 0.305 0.127 0.045\n0.9 0.42 0.4 0.38\n1 0.6 0.6 0.6"}},
      {"op": "create", "path": "/height_a", "kind": "tex.image_file", "params": {"file": "relief/height_0.exr"}},
      {"op": "create", "path": "/weight_a", "kind": "tex.image_file", "params": {"file": "relief/weight_0.png"}},
      {"op": "create", "path": "/land_a", "kind": "tex.lookup"},
      {"op": "create", "path": "/contour_a", "kind": "tex.contour", "params": {"mode": "alpha", "color": [0, 0, 0, 0.6]}},
      {"op": "create", "path": "/map_a", "kind": "tex.composite"},
      {"op": "create", "path": "/out_a", "kind": "tex.composite", "params": {"op": "multiply"}}]}'
    penumbra-cli ctl node.connect '{"from": "/height_a", "to": "/land_a", "input": "in"}'
    penumbra-cli ctl node.connect '{"from": "/land_keys", "to": "/land_a", "input": "lut"}'
    penumbra-cli ctl node.connect '{"from": "/height_a", "to": "/contour_a"}'
    penumbra-cli ctl node.connect '{"from": "/land_a", "to": "/map_a", "input": "in0"}'
    penumbra-cli ctl node.connect '{"from": "/contour_a", "to": "/map_a", "input": "in1"}'
    penumbra-cli ctl node.connect '{"from": "/map_a", "to": "/out_a", "input": "in0"}'
    penumbra-cli ctl node.connect '{"from": "/weight_a", "to": "/out_a", "input": "in1"}'
    penumbra-cli ctl node.connect '{"from": "/out_a", "to": "/proj_a", "input": "in"}'

**Looking without the room.** A `tex.remap` through a scan's `cam_to_proj`
(`scan/proj_a/cam_to_proj.exr`) puts a projector's picture into the camera's picture. Multiplied
by a photo of the relief lit white by that projector, it shows roughly what the camera would see.
The photos are the first camera picture of a scan with `"frames": true` (`scan.capture`). At the object itself, look at the object.
