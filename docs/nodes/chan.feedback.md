## What it is for

Use `chan.feedback` when a measurement should affect the process you're measuring.
For example, suppose a simulation should restart when no cells remain alive.
You can count the live cells with `chan.from_tex` and test for zero with `chan.math`.

Binding the result directly to the simulation's `reset` parameter would create a loop.
To know whether to reset, penumbra would need the result of the very frame it's about
to compute. `chan.feedback` breaks this dependency by supplying the previous frame's
result. The simulation restarts one frame after the count reaches zero.

To play channels back a chosen number of seconds later, use `chan.delay`. It can't close a loop.

## Wiring it

1. Connect the result of the test to the `previous` input of `chan.feedback`.
2. Bind `reset` on the simulation's `tex.feedback` node to the output of `chan.feedback`.

The editor draws the wire to `previous` as a dashed line, just as it does for
`tex.feedback`. The output preserves the channel names. On the first frame and immediately
after a reset, there are no previous values. The output has no channels and any bound
parameter uses its stored value for that frame.
