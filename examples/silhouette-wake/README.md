# silhouette-wake

A person moves in front of a projected wall. Stripes run across the whole wall without ever
stopping, and the person's movement bends and tears them into copies of their old outlines. The
person stays dark, so the projector does not blind them.

Every pixel counts stripes at the same steady rate. A visit from the person sets its count back.
Where the person has not been yet, upright stripes run across the wall.

- `/figure` (`person.fbx`) is an animated 3D person. `/render` draws her white on black, seen from
  the front. She walks across at two speeds, stops and raises both arms. Later she raises one arm
  as she walks. The walk repeats every 21 seconds, always with her outside the picture.
- `/person` (`sensor.wgsl`) makes this picture look like a depth camera's mask. It is blocky like a
  Kinect's (`block`), frayed at the edges (`ragged`) and has stray pixels near the floor
  (`speckle`).
- `/seen` and `/loop` remember the latest visit at each pixel. Three of five mask samples
  must reach `threshold` to record a visit. This keeps most isolated floor specks out of
  the wake. Larger clusters can still leave marks.
  From 0.05 to 0.36 seconds after a visit, `/seen` smooths the time across nearby pixels.
  It keeps the original times to tell visits apart. Times at least 0.14 seconds apart
  never blend directly. The correction then stays fixed until the next visit.
  A fast hand skips a strip of wall between two frames. `sweep` is the widest strip, in pixels,
  that `/seen` fills in. At 0 the hand leaves a comb of separate outlines.
- `/rainbow` and `/pastel` (both `show.wgsl`) draw stripes from these times. Slow movement
  packs the outlines close together. Fast movement spreads them out. The stripes tear where
  separate visits meet. The live mask blacks out every pixel at or above `threshold` immediately,
  including specks that never enter memory.

Look at `/out`. It shows `/rainbow`. For soft colours from turquoise through violet to amber, wire
`/pastel` into `/out` instead. The look that is not wired costs nothing in
a show. In the editor it still draws its thumbnail.

For your own colours, set `look` on `/pastel`. An empty `look` gives the rainbow. Set
`saturation` to zero for white stripes.

For another shape, set `width` and `height` on `/render` and `/black` together.
The person scales with height. Her path is made for the square. In a wide
picture she appears and vanishes inside the picture. `across` counts stripes over the full width.

Try:

- `/rainbow` `across` 0: no upright stripes. The wall nobody has touched pulses as a whole.
- `/rainbow` `speed`: every stripe at once, also the ones already on the wall.
- `/rainbow` `gap` 0: colour bands without the black.
- `/person` `block` 1 and `ragged` 0: a smooth black outline instead of a depth camera's.
- `/figure` `speed` 0: the person stands still and the stripes run on.
- Press R on `/loop` to forget old visits. Restarting at frame zero also clears them.

## With a real depth camera

penumbra has no depth camera input yet. A Kinect or a similar camera can still deliver its mask: a
small program that comes with the camera's SDK, or one of the free senders, sends it through Spout
or NDI.

1. Make the camera's program send a mask, white for everything nearer than the wall, black for the
   wall and beyond. Most senders offer that as a near and far threshold on the depth.
2. Add a `tex.spout_in` or `tex.ndi_in` and wire it into `/seen` `in0` and into `in1` of `/rainbow`
   and `/pastel`, in place of `/person`. Match `/black` to the mask resolution.
3. Put the mask in line with the projector. The camera sees the wall from another place than the
   projector. A `tex.mapper` between the camera's picture and those nodes moves its corners until
   the black figure covers the person. Check coverage throughout the walking area. The wall is
   only an approximation of the person's position.
4. For larger holes or persistent noise, `tex.blur` and `tex.threshold` behind the camera fill small
   holes and drop single pixels. `threshold` on `/seen`, `/rainbow` and `/pastel` sets what counts
   as the person.

The camera and the projector each add a few frames of delay. With fast movement the black figure
lags behind the person by that much.

## Credit

The person and her movements come from the
[Microsoft Rocketbox](https://github.com/microsoft/Microsoft-Rocketbox) library (avatar
`Female_Adult_12`), copyright (c) 2020 Microsoft, under the MIT license in
[person-LICENSE.md](person-LICENSE.md). `person.fbx` joins several of its movements and leaves out
the textures.
