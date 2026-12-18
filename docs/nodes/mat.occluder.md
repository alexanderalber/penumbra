## A stand-in for a real object

Suppose a column stands between a projector and a wall. To keep the wall image off
the column, model the column and use `geo.assign_material` to give it a `mat.occluder`
material. Render the scene with `tex.render` from the projector's point of view.

By default, the renderer draws the occluder first and writes only its depth. The column
casts shadows and hides the wall behind it. The render's background shows through in
its place. If you also need to hide an image composited underneath the render, set
`shows` to `black`.
