## Copies from pictures

`geo.tex_instance` draws one copy of the input geometry for every texel in `position`.
The GPU reads the transforms directly from textures, so you can move tens of thousands
of copies each frame. Copy `i` uses texel `(i % width, i / width)` from each texture.

| input | what its rgb does to the copy |
|---|---|
| `position` | moves it (x, y, z in metres) |
| `scale` | scales it per axis |
| `aim` | turns its +y towards that direction, keeping +z up |
| `color` | multiplies its colour |

Three more pictures count by their red alone.

| input | what its red says |
|---|---|
| `tile` | which tile of the material's sheet the copy shows, counted from 0 |
| `opacity` | how far the copy shows: 0 invisible, 1 as the material is |
| `glow` | what the material's `emit` is multiplied by |

For a sheet, set `sheet_columns` and `sheet_rows` on the material. Without `tile`, copy `i` shows
tile `i`, and after the last tile it starts over. See-through copies are not sorted by distance.

The node treats the RGB components as numeric data and preserves values above 1.
Generate the textures with `tex.shader` or convert channels with `tex.from_chan`,
which writes one row per channel and one pixel per sample.

## The extent box

The positions stay on the GPU. To frame the view and calculate shadow maps, penumbra
uses a cube centred at the origin as an estimate of the space the copies occupy.
Set `extent` to half the side length of a cube large enough to contain all the copies.
Copies outside the cube may lose their shadows or fall outside the framed view.

If you only need a few copies and already have a table of positions, use `geo.instance`.

To count points per pixel or draw particle trails, use `tex.scatter`. It can sum point
counts exactly without a camera or material.
