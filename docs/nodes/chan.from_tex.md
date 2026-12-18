## What it is for

Use `chan.from_tex` to control a parameter with a measurement from an image. For example,
you can adjust the brightness of a projection based on the camera feed, or restart a
simulation when almost no pixels are active.

Choose what to measure with `measure`.

| Setting | Result | Example |
|---|---|---|
| `mean` | Average value | Measure the average colour or brightness. |
| `sum` | Sum of all values | Count pixels with value 1 in a binary image. |
| `min`, `max` | Smallest or largest value | Check how bright the brightest spot is. |
| `coverage` | Fraction of pixels above `threshold`, from 0 to 1 | Find out how much of a window is covered in ice or how much of a mask is lit. |

Choose the colour channels with `components`. You can measure RGBA, RGB, red and green
(`rg`), red alone or luminance. Use `columns` and `rows` to divide the image into a
grid and measure each area separately.

- Each row produces a separate set of channels, numbered from the top (`r0`, `r1`, ...).
- Each column adds one sample to each channel, from left to right. A binding reads
  only the last sample, which corresponds to the rightmost column.

With 3 columns and 1 row, for example, the `r` channel contains three samples. A binding
uses the third. To read three pixels as three separate channels, use the `texels` layout.

## Names

Set `names` to rename the output channels in order. Use `-` to omit a channel.
For example, suppose a 1 x 1 measurement with `components` set to `rgb` stores
coverage in red and activity in green. Set `names` to `coverage activity -` to give
these channels meaningful names and discard blue.

Any remaining channels keep their default names (`r`, `g0`, ...). Inside a component,
you can route the named channels to separate outputs with one `chan.select` per output
and omit `chan.rename`.

## Every texel as a channel

With `layout` `texels` each texel of the picture gives channels of its own, with one sample
each. This is for a small state texture: a strip of timers, counters and flags that a
simulation keeps in a 1 x N or N x 1 picture.

- **Order:** texel by texel, row by row from the top left; within a texel `r`, `g`, `b`, `a` as
  `components` picks them. A 2 x 2 picture with `components` `red` gives top left, top right,
  bottom left, bottom right.
- **Names:** `names` names them in that order. A channel past the names is called `chan` with its
  number from 0, as in `chan.constant`: after two names comes `chan2`.
- **Size:** the channels follow the picture. A picture that grows gives more channels at the next
  readback; the names stay in order.
- **Limit:** at most 1024 texels. A larger picture is an error that says its size. Every frame
  something uses the channels, the texels are read back from the GPU, and the cook waits for
  them as it does for a measure of a whole picture (see below). `columns` and `rows` do nothing here. `measure` still applies,
  to one texel at a time: mean, sum, min and max all give the texel's value, and `coverage` gives
  0 or 1.

## Exact counts

Every pixel counts once, and the sums are added up in 32-bit floats. So the `sum` of a picture
of 0 and 1 is an exact count up to 16 million pixels: 1920 x 1080 is about 2 million. A mean is
good to about 7 digits. A `tex.shader` with `format` 32f is measured at its full precision.

A GPU that cannot render 32-bit floats reduces the first 16 x 16 pixels in half floats and adds
up the rest on the CPU. Counts of 0 and 1 stay exact there; other sums keep about 3 digits.

## When the numbers arrive

Usually the channels belong to the frame that just cooked. When the GPU is slow they come a
frame or two later. While stepping or recording, they always belong to their frame. The node
costs only while something uses its channels. At 1920 x 1080 it added about half a
millisecond per frame in a stepped run, most of it waiting for the GPU.

## Driving the loop it measures

If the measurement controls the simulation that produced the image, a direct binding
would create a circular dependency. Use `chan.feedback` to delay the result by one frame.

## Example

To restart a simulation when almost no pixels are active, follow these steps.

1. Connect the simulation's state texture to `chan.from_tex`. Set `measure` to `coverage`,
   `components` to `luminance` and `threshold` to 0.05. The result is the fraction of
   pixels with luminance above 0.05.
2. Connect the result to `chan.math`. Set `op` to `below` and `b` to 0.001. The output
   is 1 when fewer than 0.1% of the pixels are active.
3. Connect the output of `chan.math` to the `previous` input of `chan.feedback`.
4. Bind `reset` on the simulation's `tex.feedback` to the output of `chan.feedback`.
   The simulation restarts from `initial` one frame after the test succeeds.

To restart when the screen fills up as well, add a second `chan.math` with `op` set
to `above`. Combine the two tests with `max` before passing the result to `chan.feedback`.
