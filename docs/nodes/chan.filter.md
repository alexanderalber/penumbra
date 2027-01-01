## Which type for what

| Goal | `type` | Parameters |
|---|---|---|
| Smooth a sudden change, with separate fade-in and fade-out times | `first_order` | `rise`, `fall` |
| Start and stop smoothly without overshooting | `critical` | `rise`, `order` |
| Reduce sensor noise while preserving the shape of the signal | `bessel` | `rise`, `order` |
| Suppress high frequencies when some overshoot is acceptable | `butterworth` | `rise`, `order` |
| Average recent values, giving more weight to newer samples | `gaussian` | `window` |
| Average samples equally to cancel an oscillation with the same period as the window | `box` | `window` |
| Limit the rate of change | `slew` | `up`, `down` |
| Reduce jitter when a tracked object is stationary and follow it closely when it moves | `one_euro` | `rise`, `beta` |
| Swing past the target and settle, like a hand or a pendulum | `spring` | `rate`, `damping` |
| Remove single wrong readings | `median` | `window` |
| Follow the peaks or the lowest values | `max`, `min` | `window` |

The panel greys out parameters that don't apply to the selected filter.

## Same speed across types

For `first_order`, `critical`, `bessel` and `butterworth`, `rise` is the time in seconds
it takes the output to cover 63% of a step change. If the input jumps from 0 to 1,
all four reach 0.63 at the same time. The shape of the response differs. A higher
`order` delays the initial response but lets the output catch up faster.

The `critical` filter never overshoots. Overshoot is below 1% for `bessel`. For
`butterworth` it rises from 4% at order 2 to 8% at order 3 and 11% at order 4.

Only `first_order` has a separate `fall`. The other linear types use `rise` both ways.

## Averages

`box` and `gaussian` look at the last `window` seconds. `box` lags by half the window. `gaussian`
weighs recent values more (a half bell curve, sigma a third of the window) and lags about a quarter
of it. Channels with many samples per second (audio, a long trail) can need more history than the
node keeps; the node then shortens the window and says so in a warning.

## Median, largest and smallest

`median` gives the middle value of the last `window` seconds. A wrong reading vanishes when it lasts
less than half of `window`. At 60 frames per second a `window` of 0.05 holds three values and drops a
single wrong one, also when its frame comes late. A real jump stays a jump and comes half of `window` late. The median looks at up to
4096 values: a minute at 60 values per second, less than a tenth of a second of audio.

`max` and `min` give the largest and the smallest value of the last `window` seconds. They follow a
new peak at once and hold it for `window`.

**Even out loud and quiet music.** Wire the level into a `chan.filter` with `type` `max` and `window`
10. Then divide the level by it: a `chan.math` with `op` `divide`, the level in `a`, the filter in
`b`. The loudest moment of the last ten seconds is now 1, however loud the music plays. The division
gives 0 where the largest value is 0. Almost silent passages are raised too: put a `chan.math` with
`op` `max` and `b` 0.05 between the filter and the division to leave them quiet.

## spring

`spring` moves as if a weight hung on the input by a spring. `rate` is how often it would swing per
second without a brake. `damping` is the brake:

| `damping` | After a jump of 1 |
|---|---|
| 0 | swings for ever |
| 0.2 | shoots past by 53 % and swings a few times |
| 0.5 | shoots past by 16 % and settles |
| 1 | arrives as fast as it can without swinging past |
| 2 | creeps |

Bind the filter's output to a position or an angle, and move the input from place to place: the
object overshoots and settles at each stop. `rate` and `damping` may change in mid-swing. A jump
gives the same curve at any frame rate.

## one_euro

`one_euro` (Casiez, Roussel and Vogel, 2012) changes its smoothing with the speed of the input.
At rest it smooths like `first_order` with time constant `rise`. The faster the input moves, the
less it smooths: `beta` sets how much. Start with `beta` 0, set `rise` until the jitter at rest is
gone, then raise `beta` until fast moves no longer lag. `beta` depends on the input's units: a
position from 0 to 1 needs a larger `beta` than one in pixels.

## Timing

For a channel with one value per frame, the filter uses the time since its last
evaluation, including any skipped frames. For channels with several samples per frame,
it processes each sample at the channel's own rate.

The first value passes through unchanged. Changing `type` or `order` preserves the last
output as the starting point. Seeking backwards, running `node.reset` or pressing R
resets the filter.
