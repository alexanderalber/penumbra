## A row of numbers per entry of a choice

Use `chan.from_table` to change several settings with one selection. For example, each
visual preset might need a different number of shader iterations (`tex.shader`) and
a different hold time (`chan.clock`).

Create a table with one row per preset. Put the preset name in the first column and
the numeric settings in the remaining columns. Bind `key` to the choice parameter.
The output contains one channel per numeric column, named after the column header.

- Matching ignores case and surrounding spaces. You can reorder the rows or add a new
  choice without renumbering existing rows.
- When you change the selection, all parameters bound to the output update in the same
  frame. The lookup runs entirely on the CPU.
- If the key doesn't match, the node uses the first data row and displays a warning
  listing the available keys.

## Example

Inside a component `growth` with `@param look choice(window|snowflake|coral)` and
`@param speed float = 1 0..4`:

```
"/growth/look_table": (kind: "table.text", params: {"format": "csv", "text": "look,steps,hold\nwindow,12,5\nsnowflake,32,20\ncoral,16,5"}),
"/growth/look_values": (kind: "chan.from_table", inputs: {"in": "look_table"}, binds: {"key": "parent.look"}),
"/growth/steps": (kind: "chan.math", params: {"op": "multiply"}, inputs: {"a": "look_values"}, binds: {"b": "parent.speed"}),
"/growth/step": (kind: "tex.shader", ..., binds: {"iterations": "steps:steps"}),
"/growth/full_hold": (kind: "chan.clock", params: {"mode": "once"}, binds: {"length": "look_values:hold"}),
```

The same by command: `node.bind {param: "/growth/look_values.key", from: "parent.look"}`.
Outside a component, bind `key` to a `chan.dropdown`: a text param bound to a dropdown takes
the entry's name.
