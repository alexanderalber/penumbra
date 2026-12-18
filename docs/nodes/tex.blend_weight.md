## What it is for

When two projectors show the same image on the same surface, the overlap can be twice as
bright as the rest. `scan.blend` calculates how much light each projector should contribute
at each pixel. It saves one weight map (`weight_N.png`) per projector.

First use `tex.remap` to align the image with the projector's pixels. Then use
`tex.blend_weight` to apply that projector's weight map.

## Smooth and detail

Use `smooth` for broad areas of colour and soft light. Each projector multiplies the
image by its blend weight. If the projections are even a pixel or two out of alignment,
you may see two copies of a thin line, grid or letter. At the midpoint of the blend,
each copy is half as bright.

For sharp edges and text, select `detail` and connect the projector's `detail_N.png`
from `scan.blend` to the `detail` input. This map is 1 wherever this projector gives
the sharpest image and 0 elsewhere.

The node blurs the image with radius `size` and applies the usual blend weight to the
blurred image. It then applies the detail map to the difference between the original
and the blurred image. Only one projector draws the fine detail at any given pixel,
while the overall brightness still changes smoothly across the overlap.

Without a `detail` input, the node warns you and uses the same weights as `smooth`.

## Choosing size

Set `size` slightly larger than the alignment error in projector pixels. Try 8 to start.
A larger radius preserves sharp lines but can widen the faint halo in a narrow dark gap
next to a bright area. The other projector still contributes blurred light in the gap,
and the projector drawing the detail can't subtract that light.
