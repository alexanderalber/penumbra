# Glossary

**Binding.** A binding lets a channel or table cell control a parameter. For example, a
low-frequency oscillator (LFO) can vary an image's brightness. Drag a wire from a `chan`
output to the parameter row or click the link button at the end of the row. Removing
the binding restores the value you entered. See [Bindings](concepts.md#bindings).

**Blend.** When two projectors overlap, the overlap can look twice as bright as the rest
of the image. Blending reduces each projector's contribution in that area. With a camera,
[`scan.blend`](scanning.md#6-blend-scanblend) calculates how much light each projector
should contribute. Without a camera, adjust the [soft edges](mapping-without-camera.md#two-projectors-side-by-side-the-soft-edge)
of two `tex.mapper` nodes. In compositing, *blend mode* means the operation used to combine
two images, such as `add` or `multiply`.

**Channel.** A named series of numbers, such as the audio `level` or the mouse position
`x`. A channel can supply one value per frame or many samples at once, as in a spectrum
or a history of recent values. Green wires carry channels. Use a binding to control a
parameter with a channel.

**Component.** A node that contains a network. Group nodes into a component to keep the
editor tidy or reuse part of a network. Select the nodes and press Ctrl+G. Press I to
enter the component and U to leave it. Saved components appear on the `library` tab in
the add dialog. See [Components](concepts.md#components).

**Content library.** A collection of ready-made components. For example, you can fill a
scanned crate with virtual water, move a light around a pumpkin or draw contour lines.
Open the `library` tab in the add dialog or browse the [catalogue](../library/README.md).

**Control channel.** A local connection that lets scripts, command-line tools and Claude
Code control the running app. Every editor action is available as a JSON command.
The default port is 9880. Use `penumbra-cli ctl` to send a command. See [Control](control.md).

**Cook.** A node *cooks* when it computes its outputs. Most nodes only run when another
node, the viewer or a thumbnail needs a result and the previous result is out of date.
The editor marks unused nodes "not cooked". See [How the network runs](concepts.md#how-the-network-runs).

**Cue.** A signal that triggers an action during a show. For example, a key press, an OSC
message from QLab or a lighting desk, or a step in `chan.sequence` can switch a channel
on. Bind that channel to restart a clock, a show or a clip. See
[Video clips on cue](concepts.md#video-clips-on-cue).

**Custom parameters.** A component can define its own parameters, called *custom parameters*
in TouchDesigner. Add an `@param` line to the component's `params` text. For example,
`@param preset choice(coral|maze) = coral` creates a choice with two options and selects
`coral` by default. See [Components](concepts.md#components).

**Expose.** To make an internal parameter editable from outside a component, add a line
such as `@expose speed = noise1.speed` to the component's `params` text.
See [Components](concepts.md#components).

**Face.** A flat part of a scanned scene, such as a lid, the side of a box or a wall.
`scan.scene` assigns each face a number so you can display different content on each one.
Numbers can change when you rescan. Use named regions for groups you want to keep.
See [Scanning](scanning.md#5-faces-and-objects-scanscene).

**Family.** The part of a node type before the dot. For example, `tex.noise` belongs to
the `tex` family of image nodes. Its header colour matches the family colour in the add
dialog. See [Nodes, families and data kinds](concepts.md#nodes-families-and-data-kinds).

**Feedback.** A loop that uses the previous frame to generate the next one. This can
produce trails, echoes or growing patterns. Connect the end of the chain to the `previous`
input of [`tex.feedback`](reference/nodes.md#texfeedback). Try the `feedback` example.

**Helpers window.** The window for setting up a show: displays and projectors, test patterns,
blend and colour match, resolution, saved state, OSC and audio. Right-click on empty canvas and
choose **Helpers**. See [The Helpers window](helpers.md).

**Linear light.** In penumbra, a pixel value of 0.5 represents half as much light as 1.
We perceive a value near 0.2 as mid-grey. Colours copied directly from a paint program
or Shadertoy can therefore look pale. [Convert them to linear light](shaders.md#from-shadertoy-and-glsl)
before using them in a shader. penumbra converts hex colours in palettes automatically.
Values above 1 retain their extra brightness until output.

**Lock.** Lock a node to keep its current outputs even if its inputs change or disappear.
This is useful for calibration results or expensive calculations. A locked node stops
processing and retains its outputs across restarts.
See [What the editor shows](concepts.md#what-the-editor-shows).

**Mapper.** A `tex.mapper` prepares an image for one projector. Drag the four corners to
align the projection, warp the mesh to fit a curved surface and soften the edges where
projectors overlap. See [Mapping without a camera](mapping-without-camera.md).

**MCP.** The Model Context Protocol, how Claude Code and other AI clients talk to tools.
`penumbra-cli mcp` lets them drive penumbra and see its pictures. See [Control](control.md#mcp-server).

**Node.** One operation in a network. For example, `tex.noise` generates an image and
`tex.level` adjusts its brightness. A node can have inputs, outputs and parameters.

**Node reference.** A parameter that identifies another node by path. For example,
the `node` parameter of `tex.select` lets you use an image from another component
without running a wire between the two. A dashed line indicates the reference in
the editor. See [Paths](concepts.md#paths).

**Object.** In a scan, an object is a non-planar part of the scene, such as a vase,
pumpkin or person. `scan.scene` and `scan.objects` produce masks that let you place
content on these objects in the camera image. See [Scanning](scanning.md).

**Param.** Short for *parameter*, a setting on a node. Each row in the parameter panel
lets you set a value such as a number, colour, choice or file path. Click the circled
"i" beside the name for help. See [Params](concepts.md#params).

**Piece.** A section of a show, such as the introduction. Each piece has a network that
produces an image. Use `chan.sequence` to play pieces in order or `tex.switch` to select
one with a key or cue. See [Shows](concepts.md#shows).

**Port.** An input or output on a component. Each port corresponds to a node inside
the component. For example, an image you connect to an input on the outside becomes
available inside at the corresponding `tex.in` node.
See [Component ports](reference/nodes.md#component-ports).

**Premultiplied alpha.** Each pixel stores its colour multiplied by its opacity.
For example, 50% opaque white has RGBA values of `0.5, 0.5, 0.5, 0.5`. Fully transparent
pixels are black. In a shader, return `vec4f(colour * alpha, alpha)`. Colour parameters
use straight alpha, so enter the original colour in the colour picker.

**Projector.** An `out.projector` node sends an image to the screen selected with
`display`. Turn on `window` to use a desktop window instead of full screen. Each output
has its own colour correction and test patterns. See [Helpers](helpers.md#outputs).

**Region.** A named group of scanned faces that you want to treat as a single surface.
For example, the panels and ribs on the front of a crate can form one region.
`scan.regions` creates the groups. You can merge and name them in the viewer.
Region names survive a rescan. See [Regions](scanning.md#51-regions-scanregions).

**RON.** Rusty Object Notation, the text format used for `project.ron` and component
files. Sorting nodes and writing one per line makes changes easy to review in Git.
penumbra detects edits to the file while running. See [The project directory](concepts.md#the-project-directory).

**Scan.** A camera records the stripes projected onto a scene. From these images,
penumbra maps projector pixels to camera pixels, identifies faces and objects and
calculates how to blend overlapping projections. A scan takes about 20 seconds per
projector in a dark room. See [Scanning](scanning.md).

**Scene.** In 3D, the geometry, materials, lights and camera used by `tex.render`.
In scanning, the folder where `scan.scene` stores detected faces and objects. Both
`scan.regions` and `scan.face_template` use those files, as do the content components.

**Screen mapper.** A `view.screen_mapper` is the camera of a screen that stands in the room. The
screen then shows a 3D scene like a window, right from one viewer's position. See
[Screens in a room](mapping-without-camera.md#screens-in-a-room-a-window-for-each).

**Show clock.** The shared time source for animations. It counts 60 frames per second
from zero when a project opens. Pause or resume it in the status bar. See [Time](concepts.md#time).

**Show mode.** A mode that prevents accidental edits and project switches during a
performance. Live inputs and controls keep working. If the editor fails or the GPU device
is lost, penumbra tries to restart. Press Ctrl+Shift+L or right-click empty canvas and
choose **Show mode**. See [Show mode](getting-started.md#show-mode).

**State.** Data a node keeps between frames, such as the previous image in a feedback
loop, cached frames or a background learned by a tracker. To keep it across restarts,
enable **keep node state across restarts** in the Helpers window. Press R to reset
the selected nodes. See [State](helpers.md#state).

**Surface.** The image shared by several `tex.mapper` nodes connected to the same source.
Each mapper displays a `region` of that image. Overlapping regions can blend together.
`tex.shapes` uses the coordinates of the shared image for its masks. On `tex.surface_mapper`
a surface is one face of the object, such as a wall or a window.

**Thumbnail.** A small live preview on a node. By default, previews update when there
is time left after rendering the outputs. Right-click the editor to keep them live,
update them only when time permits or turn them off.
See [What the editor shows](concepts.md#what-the-editor-shows).

**Viewer.** The large preview on the right. It shows the output of the selected node
or the node you pinned with `pin`. You can also edit mapper corners, shapes and scanned
regions directly in the viewer. See [The viewer](getting-started.md#the-viewer).

**Wire.** A connection from a node's output to an input of the same data kind.
The colour identifies the kind. A wire carries the entire output. Only feedback inputs
can close a loop. See [Nodes, families and data kinds](concepts.md#nodes-families-and-data-kinds).
