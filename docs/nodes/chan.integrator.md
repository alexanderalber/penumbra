## What it adds up

`chan.integrator` accumulates each input channel over time. For example, if the input
is a velocity in metres per second, the output is displacement in metres. A constant
input of 0.25 adds 0.25 each second. An input that alternates between positive and
negative values moves the output back and forth. Each output keeps its input's name.

For a single value per frame, the node multiplies the current value by the time since
the last evaluation and adds the result to the running total. If the node skipped frames,
the current value applies to the whole interval. For channels with multiple samples,
such as a trail or audio, the node integrates each sample at the channel's own rate.

## Limits

- `limit: loop` wraps from `max` back to `min` and the other way round: an angle (`min` 0, `max`
  360) or a scroll position that never runs away.
- `limit: clamp` stops at `min` and `max`.
- `limit: none` keeps adding without end.

The initial value is 0, adjusted according to `limit`. For example, if the range excludes
0 and `limit` is `clamp`, the initial value is the endpoint nearest 0. Turning on `reset`
holds the output at its initial value. Seeking backwards, running `node.reset` or
pressing R also resets the total.

## Example

To make an object spin faster as the music gets louder, use `chan.math` to scale the
`level` channel from `chan.beat_analysis` to degrees per second. Feed the result into
`chan.integrator` with `limit: loop`, `min` 0 and `max` 360. Bind the object's rotation
to the output.
