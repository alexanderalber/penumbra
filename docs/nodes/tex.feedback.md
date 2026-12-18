## What it is for

Use `tex.feedback` to make a trail, an echo or a pattern that evolves over time. The
node feeds the previous frame back into the chain. For example, if the chain shifts the
image a few pixels and dims it slightly, each successive copy moves farther and fades.

## Wiring it

1. Add `tex.feedback` and connect a starting image to `initial`. A black `tex.constant`
   works well for most trails.
2. Connect the feedback output to the nodes that should process the previous frame.
3. Connect the last node in the chain to `previous` on `tex.feedback`. The editor draws
   this wire as a dashed line. It carries the previous frame, so the current frame can
   be computed without waiting for its own result.

The node outputs `initial` until the chain produces its first frame and whenever `reset`
is on. Press R, click the reset button or run `node.reset` to clear the loop.

## Keeping it in check

Every step repeats every frame, so small values matter: a `tex.level` with `brightness` 0.96
lets a trail die out within a few seconds, at 1 nothing ever fades and the picture fills up. A
`tex.transform` with `scale` 1.01 zooms the trails slowly outwards. Mix new content in near the
end of the chain (a `tex.composite` with the content as `in1`), or the loop has nothing to
work on but `initial`.

With `persist` on (the default), the loop's last frame goes into the state snapshots, so a
restart carries on from where it stopped.

## Several runs per frame

Set `repeat` to 3 to run the loop three times per frame. Each pass starts with the
previous pass's result. The show clock stays fixed between passes. A trail grows three
times as fast as with `repeat` set to 1, and the loop does three times as much work.

Input sources outside the loop and nodes that use the final result still run once per
frame. A second feedback node participates in every pass if it both feeds the loop and
receives a direct connection from a node in the loop at `previous`. If the connection
passes through other nodes, the second feedback runs once per frame. See
[A step of several nodes](../shaders.md#a-step-of-several-nodes).

## Example

In the `feedback` example, the loop zooms, rotates, dims and shifts the hue of the
previous frame before adding fresh text. The letters leave trails that drift outwards
and change colour.
