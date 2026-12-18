## What it counts

`chan.derivative` measures how fast each input changes and keeps the channel names.
For example, the derivative of position is velocity. If a value increases by 2 every
second, the output is 2 with `per: second` or 2/60 with `per: frame` at 60 frames per
second. `chan.integrator` performs the inverse operation.

For a channel with one value per frame, the node compares the current value with the
previous one and accounts for the time between evaluations. For a channel with several
samples per frame, it compares consecutive samples. In that case, `per: frame` gives
the change per sample. The first output value is 0.

## Spikes

If you switch scenes or a tracker loses a blob, the sudden change in position can produce
a spike in velocity. Set `limit` to `clamp` to keep the result between `min` and `max`.
If the input jitters, smooth it with `chan.filter` before taking the derivative.
