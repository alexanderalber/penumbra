## What it is for

Use `chan.math` to scale, shift, limit or compare channel values. For example, an audio
level ranges from 0 to 1. Multiply it by 360 to control a rotation in degrees.

## Two inputs, or one and a number

Connect the channels you want to change to `a`. For operations that need a second value,
you can supply a constant or another set of channels.

- **Leave `b` disconnected** to use the numeric parameter `b` for every channel in `a`.
  For example, `add` with `b` set to -0.5 shifts the range 0 to 1 to the range -0.5 to 0.5.
- **Connect `b`** to pair channels by name. If there's no exact match, the node tries
  the name without any trailing digits. If that also fails, it uses the first channel
  in `b`. A single channel in `b` therefore applies to every channel in `a`.

For example, a tracker supplies `x1`, `y1`, `x2` and `y2`. To scale the two axes
independently, multiply by a `chan.constant` with channels `x` and `y`. Both `x1` and
`x2` use `x`, and both `y1` and `y2` use `y`.

The output keeps the names and sample counts from `a`. The node processes each sample
independently, including samples in a spectrum or trail.

## Which op for what

| to ... | op | b |
|---|---|---|
| scale (0 to 1 into 0 to 360) | `multiply` | 360 |
| shift (move the centre) | `add` or `subtract` | the shift |
| cap at a highest value | `min` | the cap |
| keep above a lowest value | `max` | the floor |
| count round and round (an angle that grows into 0 to 360) | `modulo` | 360 |
| make steps (whole numbers only) | `floor` | 1 |
| bend a curve (gentle start, steep end) | `power` | 2 |
| switch something on for one piece of a show | `equal` | the piece's number |
| make a swing from an angle that grows (-1 to 1 and back) | `sin` or `cos` | not used |
| drop the sign (how far from 0, either way) | `abs` | not used |
| find the direction of a movement (from a speed in x and y) | `atan2` | the x channel, with y in `a` |

To map 0 to 1 onto 20 to 80, use `chan.range`. To add up the channels of one input or find the
largest of them, use `chan.analyze`.

`sin`, `cos`, `tan` and `abs` ignore `b` even when connected. Angles are in radians.
To convert degrees to radians before `sin`, multiply by 0.0174533 (pi / 180). The result
of `atan2` ranges from -pi to pi. Multiply by 57.2958 to convert it to degrees.

## Example

To rotate an image by up to 90 degrees as the music gets louder, connect `chan.beat_analysis`
to `chan.math`. Set `op` to `multiply` and `b` to 90. Bind `rotate` on `tex.transform`
to the resulting `level` channel.
