## What it is for

Use `table.from_chan` to control the positions of rigid bodies (`physics.bodies`)
or copies of a model (`geo.instance`) with an LFO, an audio level or a tracker.
The node converts the channels to a table on each frame.

The conversion preserves the numeric values. Use `chan.math` upstream to scale or offset
them, then `chan.rename` to supply the column names the receiving node expects. For
positions in metres, use `tx`, `ty` and `tz`.

## The three layouts

- **`columns`:** each channel is a column, named in the first row. Channels with one value each
  give one row. Channels with many samples give a row per sample.
- **`rows`:** each channel is a row, its name in the first cell.
- **`numbered`:** the number at the end of a channel's name picks the row. `x1`, `y1`, `x2`, `y2`
  give the columns `x` and `y` and two rows. A channel without a number fills its column in
  every row: one `tz` gives every row the same height.

With `numbered`, the rows run from the lowest number to the highest. A number that no channel
has gives a row of empty cells. `keep` names a column: rows with 0 there are left out. With the
`chans` of a `tex.blob_track`, `keep` set to `id` leaves out the slots that hold no blob.

`names` off leaves out the names. Most nodes that read a table need them.

## Example

To move a box from side to side with an LFO, create a driven group with one body.

1. Add `chan.lfo` and set `name` to `tx`.
2. Add `chan.constant` and set `name0` to `tz` and `value0` to 0.5.
3. Connect both nodes to `chan.merge`.
4. Connect the merged channels to `table.from_chan`. The table has a header `tx,tz`
   and one data row, for example `0.7071,0.5`.
5. Connect the table to `physics.bodies`, set `mode` to `driven` and connect the group
   to `physics.rigid_bodies`.

For the blobs of a tracker, the library component `blob_bodies` builds such a table. The
[physics.bodies guide](../reference/nodes.md#physicsbodies) shows how to use it.
