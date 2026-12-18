## What it is for

`tex.null` passes an image through unchanged, without copying it. Use it to give part
of your network a stable name.

- **Keep references intact.** Put a null at the end of a chain and point bindings or
  `tex.select` at its path. You can rebuild the chain without updating those references.
- **Monitor an intermediate result.** Pin the viewer to a null to keep watching that
  part of the network while you work elsewhere.
- **Organise wires.** Where several nodes use the same image, connect them to a null
  with a descriptive name such as `content`, `mask` or `camera_clean`.

Other data types have equivalent nodes. For example, bind parameters to `chan.null`
so you can change the calculation upstream without replacing the bindings.
The other variants are `audio.null`, `table.null`, `pts.null`, `geo.null`, `mat.null`,
`light.null`, `view.null`, `vol.null` and `physics.null`.

Each null shows the same preview as its input, such as a rendered material, an audio
waveform or a line drawing of the lights or camera.
