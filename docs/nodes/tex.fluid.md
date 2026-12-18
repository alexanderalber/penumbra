## How it works

`tex.fluid` simulates a two-dimensional fluid on the GPU using Stam's Stable Fluids
method. To make finer swirls, increase `size`, the width in pixels of the velocity grid.
A finer grid costs more to simulate. Increase `width` and `height` to sharpen the dye
image without changing the flow.

Each show frame, the solver applies forces from the `force` image and the `splats` table.
The `vorticity` setting restores small swirls. The flow then transports its own velocity.
A positive `viscosity` smooths the velocity field. The solver uses `iterations` pressure
steps to reduce divergence, then moves the dye through the resulting flow.

## Time and state

The simulation retains velocity, dye and pressure between frames. Pausing the show
pauses the simulation. After a skipped frame, the next step covers more time, up to
0.05 s. If the clock moves backwards, the simulation advances by one frame.

Changing `size` or the output dimensions resamples the current simulation. Enable
`persist` to save velocity and dye in state snapshots and resume after a restart.
To return to still fluid with no dye, enable `reset`, run `node.reset` or press R.

## Typical networks

- Camera motion: `tex.video_in` into `tex.optical_flow`, its output into `force` as it is. People
  moving in front of the camera stir the fluid.
- Tracked blobs: `tex.blob_track`'s table into `splats` as it is (columns `x`, `y`, optionally `vx`,
  `vy`, `r`, `g`, `b`, `radius`; at most 64 rows).
- A mask into `obstacles` (solid where brighter than half) makes the fluid flow around a shape;
  `edges` decides whether the picture's border is a wall or lets the fluid out.
- The `velocity` output into `tex.displace` (midpoint 0) moves any picture along the flow.

## tex.fluid or tex.liquid

Take `tex.liquid` instead for a liquid with a surface, such as water that is poured in, falls and
pools at the bottom; `tex.fluid` fills the whole picture and suits smoke, ink and swirls. Both
take the same `force` picture and `splats` table, so one camera or tracker drives both.
