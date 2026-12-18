## What it is for

To use another node's image without drawing a wire across the network, set `node` to
that node's path. The editor shows the reference as a dashed line.

- **Across components.** A `tex.select` inside a component can read an image from
  elsewhere in the project without an extra input port.
- **Shared images.** Use several `tex.select` nodes to access the same camera feed or
  mask in different parts of a network.
- **Switching sources.** Change `node` over the control channel to select another image.

## Naming the node

Relative paths start in the network containing `tex.select`. Use `x` for a neighbouring
node, `../x` for a node one level up or `sub/x` for a node inside `sub`. Relative paths
within a component still work when you move it or save it to the library. An absolute
path such as `/a/b` starts at the top level.

If the source has multiple outputs, set `output` to the output number, counting from 0.
For example, choose 1 for the `data` output of `tex.render`.

To keep the reference valid while rebuilding a chain, point `tex.select` at a `tex.null`
at the end of the chain.
