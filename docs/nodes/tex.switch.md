## What it is for

Use `tex.switch` to change scenes during a show or switch between a test pattern and
the live projection. Connect the images to `in0`, `in1` and so on. Each connection adds
a free input below it. Change `index` by hand or bind it to a key, timer, OSC message
or MIDI control.

## Which input

`index` counts the wired inputs from 0, in order, and skips the gaps: with `in0`, `in1` and `in4`
wired, 2 is `in4`. An index past the last input shows the last one.

## Cut or crossfade

With `blend` off, the picture cuts from one input to the next, and a fractional index rounds down
(1.7 shows input 1). With `blend` on, a fractional index mixes the two inputs either side: 1.25
is three quarters of input 1 and a quarter of input 2. Move `index` smoothly from 1 to 2 and the
picture crossfades. The mix has the size of the lower input.

For two fixed pictures and a mix amount, `tex.cross` is the simpler node. For a show that runs
on a timeline, with cuts and fades at set times, use `tex.sequence`.

## The inputs not shown

With `inactive: cook` (the default), every chain keeps running whether it is shown or not.
Switching is instant and every input is up to date, but all of them cost GPU time.

With `inactive: skip`, only the visible chain runs, or both chains during a blend.
This saves GPU time when a show includes several expensive scenes. Switching to a
skipped chain can delay the first frame while the chain runs again. Video playback
may take a moment to catch up. Feedback loops, caches and time machines resume where
they stopped.

The editor still refreshes thumbnails of skipped chains once a second. If that extra
frame causes a visible pause, right-click the empty canvas and set thumbnails to
"when free" or "never".

## Example

Scenes on the number keys: wire four scenes into `in0` to `in3`, add a `chan.keyboard_in` (its
`keys` are `1 2 3 4` by default) and bind `index` to its `last` channel. Key 1 shows `in0`, key 2
`in1`, and so on. With `inactive: skip`, only the scene on screen costs anything.
