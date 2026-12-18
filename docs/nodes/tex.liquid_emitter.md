## How it pours

The emitter releases particles from a line perpendicular to the flow. Set `width` in
image heights, choose the flow `direction` and set `speed` in image heights per second.
Multiply `width` by `speed` to get the area of liquid emitted per second.

For example, a stream 0.04 image heights wide moving at 0.5 image heights per second
adds 0.02 square image heights per second. At the default `tex.liquid` grid resolution,
that's about 3700 particles per second.

Choose liquid, sand or snow with `material`. You can connect several emitters to one
`tex.liquid` node to pour sand into a pool of water, for example.

Disable `on` to stop the flow immediately. Bind `on` to a channel to control when the
emitter runs, or bind `position` to move the stream.

## Emitters from a table

Any table can be an `emitter` input of `tex.liquid`, one emitter per row. Its first row names the
columns. `x` and `y` are required, every other column is optional:

| column | meaning | when the column is missing |
|---|---|---|
| `x`, `y` | the stream's middle, as shares of the picture from the top left | required |
| `width` | how wide the stream is, in picture heights | 0.04 |
| `vx`, `vy` | which way and how fast it pours, picture heights per second, y down | 0 and 0.5 |
| `on` | 1 pours, 0 stops; 0.5 and above counts as on | 1 |
| `material` | `liquid`, `sand` or `snow`, or their numbers 0, 1, 2 | `liquid` |

The node's params become `vx` and `vy` as `direction` scaled to `speed`. A table names the
velocity directly, as a tracker's table does.

A row with a cell that is not a finite number, or an unknown material, is left out. A
`table.text` with commas between its cells needs `format` set to `csv`.
