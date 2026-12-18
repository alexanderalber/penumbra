## Lettering you can fly around

`geo.text` creates solid 3D letters in any font supported by `tex.text`. The letters
stand upright facing -y. To read them, place the camera on the negative y axis facing
+y. Use `align` to position the text along x. The block is centred vertically at z = 0
and extends equally far on either side of y = 0.

**A black body with lit edges.** Assign `mat.wireframe` to `out`. Set `edges` to
`polygons` and `faces` to `filled`. This outlines the front and back faces and any
sharp corners along the sides. Internal triangle edges and the segments that approximate
curves stay hidden. A rounded side has no line along its depth, even at the silhouette.

**A lit front on a dark body.** Assign `mat.occluder` to `out` with `shows` set to `black`.
Use `geo.assign_material` to apply a material to `front`. Move `front` slightly towards
-y with `geo.transform` to prevent flickering where the surfaces coincide. A texture on
`front` spans the full block of text, so a single image covers all the letters.

**Limits.** The node truncates text at 4096 characters or about a million triangles.
It clamps `size`, `depth` and `spacing` to their allowed ranges. It skips groups of
touching glyphs with more than 8192 segments and outlines with invalid coordinates.
Each of these cases produces a warning. Overlapping and self-intersecting outlines
use the same fill rule as 2D text, so overlaps leave no internal lines.
