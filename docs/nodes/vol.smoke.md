## Smoke with several emitters

Connect each `vol.emitter` to a separate `emitter` input. The limit is 64 emitters
across all inputs. Where emitters overlap, each acts on the result of the preceding
ones in input order. The `smoke` example has three emitters. One moves from side to
side because its x coordinate in `position` is bound to `chan.lfo`.

Keep the emitter at least 1 m from the open boundary behind it. Any closer and air can
enter in a straight jet, leaving streaks. A moving emitter with a lot of `fuel` can
also leave thin streaks along its path. Reduce `fuel` and set `correction_rate` to 2
to keep the edges clean. Use `advection: smooth` to remove the streaks.

## Obstacles

Connect each `vol.obstacle` to an `obstacle` input. The limit is 64 obstacles across
all inputs. Smoke flows around obstacles. Any smoke inside them disappears and
emitters inside them produce no smoke.

`tex.render_volume` renders only the smoke. If you want the obstacle itself to be
visible, render its geometry separately.

You can bind `position` to move an obstacle. The simulation treats the obstacle as
stationary at its new position each frame, so it clears smoke without pushing it along.

Obstacles occupy whole grid cells. At low `resolution`, round surfaces appear stepped.
An obstacle thinner than a cell can fall between cells and have no effect.

You can also supply obstacles as a table with the same position and shape columns as
an emitter table.

To inspect the setup, enable `show_emitters`, `show_obstacles` and `show_grid` on
`tex.render_volume`. These overlays appear only on `out`. The `density` output stays
unchanged.

## Emitters from a table

Any table can be an emitter input, one emitter per row. Its first row names the columns. `x` and `y`
are required, every other column is optional:

| column | meaning when the column is missing |
|---|---|
| `x`, `y` | required: the emitter's centre, in the metres of the box |
| `z` | 0 |
| `type` | `sphere`; `box`; also 0 and 1 |
| `size_x`, `size_y`, `size_z` | 0.5 m each, for a box |
| `radius` | 0.3 m, for a sphere |
| `vx`, `vy`, `vz` | 0, 0.8 and 0 m/s |
| `smoke`, `temp`, `fuel`, `correction_rate` | 0.5, 2, 1, 0.5 |

A row with a cell that is not a finite number is left out. A `table.text` with commas between its
cells needs `format` set to `csv`. With its default, `lines`, every row is one cell.

## Driving emitters from a tracker

`tex.blob_track` gives `x` and `y` as shares of the picture: `x` 0 is the left edge, `y` 0 the top.
Emitters want metres, so put a `script.python` between them: `blobs` into `table0`, the node's
`table` output into `emitter0`, `cook` set to `every frame`.

```python
BOX_CENTER = (0.0, 0.0)
BOX_SIZE = (8.0, 4.5)

def cook(cx):
    cx.table.append(["x", "y", "radius", "vy", "smoke", "temp", "fuel"])
    rows = cx.tables[0] or []
    if len(rows) < 2:
        return
    ix, iy = rows[0].index("x"), rows[0].index("y")
    for row in rows[1:]:
        x = BOX_CENTER[0] + (float(row[ix]) - 0.5) * BOX_SIZE[0]
        y = BOX_CENTER[1] + (0.5 - float(row[iy])) * BOX_SIZE[1]
        y = max(y, BOX_CENTER[1] - BOX_SIZE[1] / 2 + 1.0)  # 1 m above the lower edge
        cx.table.append([x, y, 0.25, 1.0, 1.5, 2.5, 2.0])
```

Set `BOX_CENTER` and `BOX_SIZE` to the `center` and `size` of `vol.smoke`. The formula puts the
picture's edges on the box's edges along x and y.
