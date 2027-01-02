# penumbra documentation

If you're new to penumbra, follow [Getting started](getting-started.md) to build a
network that changes the brightness of an image over time. You can try it on one screen
or send the result to a projector.

Click `?` on a node to open its entry in the [offline manual](penumbra.html). The manual
includes these guides and both references. Use the [search box](getting-started.md#the-documentation-page)
to find a node, a command or a topic.

## Working in the editor

- [Concepts](concepts.md) explains how data moves through a network, when nodes run and
  how to control a parameter, reuse a component or undo a change.
- The [glossary](glossary.md) defines terms such as *binding*, *cook* and *premultiplied alpha*.
- [Looking around in 3D](navigation.md) shows how to inspect a scene without changing
  the rendered output, with a mouse or a 3D mouse.
- [The Helpers window](helpers.md) covers projector outputs, resolution, checks before a
  show, persistent state, OSC, HTTP and audio.

## Projection and tracking

- [Mapping without a camera](mapping-without-camera.md) explains how to align a projection by
  eye, warp an image with a mesh, give each face of an object a picture of its own, turn
  screens in a room into windows onto a 3D scene, draw masks and blend overlapping projections.
- [Scanning](scanning.md) uses a camera and projected patterns to map content onto objects
  and align multiple projectors.
- [Camera](camera.md) covers webcams, capture cards, noise reduction and optical flow.
- [Tracking](tracking.md) shows how to follow moving objects in a camera feed and use
  their positions to control a network.

## Sound, lighting and external controls

- [Audio](audio.md) covers playback, synthesis and analysis, including loudness, tempo,
  beats and bars.
- [DJ gear](dj-link.md) explains how to read tempo, beat and bar information from Pioneer
  and AlphaTheta equipment over Pro DJ Link.
- [DMX](dmx.md) covers sending data to lights via Enttec Open DMX USB, Art-Net, sACN or
  DDP and receiving Art-Net or sACN from a lighting desk.
- [Serial, UDP and TCP](serial-udp-tcp.md) shows how to exchange data with sensors,
  microcontrollers and other programs.
- [Data from the web](web-data.md) explains how to turn JSON, CSV or text from a web address
  into a table.

## Capturing, sharing and recording

- [Screen capture](screen.md) uses a monitor or a single window as a video source.
- [Spout](spout.md) shares images with other programs on the same Windows computer.
- [NDI](ndi.md) sends and receives video and audio over a network.
- [Recording](recording.md) explains how to record a show in H.264 or ProRes.

## Building effects and automating penumbra

- [Points](points.md) covers particles, trails, flocks and other effects that use points
  on the GPU. It also compares the nodes with TouchDesigner's POPs.
- [Simulations](simulations.md) explains how to choose a simulation, adjust its behaviour
  and connect it to live inputs.
- [Shaders](shaders.md) covers WGSL, porting from Shadertoy, feedback effects that respond to music
  and shaders that run once per point.
- [Scripts](scripts.md) shows how to write Python code for a `script.python` node.
- [Control](control.md) covers the JSON control channel, `penumbra-cli ctl`, the MCP
  server, headless runs and environment variables.

## Examples and reference

- Open an [example project](../examples/README.md) to inspect a working network.
- Browse the [content library](../library/README.md) for effects you can add to your own
  project from the `library` tab in the add dialog.
- The [node reference](reference/nodes.md) lists inputs, outputs and parameters for each
  node type. Some entries include longer guides from `nodes/<kind>.md`.
- The [command reference](reference/commands.md) lists the commands available over the
  control channel.

Both references are generated from the code.
