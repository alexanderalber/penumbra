# penumbra

penumbra is a free, open-source alternative to TouchDesigner for live visuals and
interactive art installations.

Each block in the editor is a *node*. Connect nodes to control the flow of video,
audio, or other signals. For example, use a camera to track a visitor's hand
and make a projected circle follow it. This *network* keeps running while you edit it.

![The curl-noise network on the left, with notes beside the nodes. The selected node's settings and the resulting image appear on the right.](assets/screenshot.png)

[Download](https://github.com/alexanderalber/penumbra/releases/latest) ·
[Getting started](docs/getting-started.md) · [Examples](examples/README.md) ·
[Documentation](docs/README.md) · [Coming from TouchDesigner](#compared-with-touchdesigner)

## Gallery

These projects ship with penumbra. Open any of them for details.

| [Music synthwave](examples/music-synthwave/README.md) | [Liquid bodies](examples/liquid-bodies/README.md) |
|---|---|
| ![A wireframe glider flies between rows of paper lamps towards a striped sun under a purple nebula. Flight instruments appear over the scene.](assets/gallery/music-synthwave.jpg) | ![Orange boxes and yellow balls sink through a turbulent blue pool, leaving air pockets and spray. A pale bar turns underwater on the right.](assets/gallery/liquid-bodies.jpg) |
| Audio-reactive visuals. Music plays from a file while penumbra renders a synthwave world that moves to the beat. | Boxes and balls displace water as they sink to the bottom of a pool. A rotating bar stirs the water. |

| [Smoke](examples/smoke/README.md) | [Projection room](examples/projection-room/README.md) |
|---|---|
| ![Three columns of pale yellow flame turn pink and fade into purple smoke against a black background.](assets/gallery/smoke.jpg) | ![A projected title on the back wall of a room with a cube and a chrome ball. Sunlight through a side window casts the colours of a stained-glass panel onto the wall.](assets/gallery/projection-room.jpg) |
| Combustion is simulated in real time, and the flames and smoke are rendered using ray marching. | A virtual projector illuminates a virtual room. You can try out a projection mapping idea before you go on site. |

| [Materials](examples/materials/README.md) | [Projection boxes](examples/projection-boxes/README.md) |
|---|---|
| ![A copper ball under green verdigris, a glazed blue and white ring and a black crust ball with glowing cracks lie on stone slabs. A lump of liquid gold floats above them.](assets/gallery/materials.jpg) | ![A dark room with a stack of boxes, a column and a ball. Glowing stripes, squares, frames and rings cover the faces and follow every edge.](assets/gallery/projection-boxes.jpg) |
| Copper, glaze, lava and stone from pictures that shaders draw. A moving picture shapes the liquid gold. | Projection mapping on a virtual stack of boxes. Each face shows its own picture. Use it to practise without a projector. |

<details>
<summary>More examples</summary>

In [curl-noise](examples/curl-noise/README.md), shaders simulate thousands of particles
in a 3D curl noise field. The particles are then used as input for geometry instancing.
The screenshot at the top of this page shows the network. The example was inspired by
threedashes' video ["TouchDesigner _03 Curl Noise"](https://www.youtube.com/watch?v=DkSwEY-m9GA).

![Purple, pink and pale yellow sticks swirl in a flow field.](assets/gallery/curl-noise.jpg)

[liquid](examples/liquid/README.md) shows a 2D simulation of water and sand.

![Three streams of water flow over grey letters into a basin and drain through a gap in its floor. Sand spills off a shelf on the right.](assets/gallery/liquid.jpg)

[rigid-bodies](examples/rigid-bodies/README.md) demonstrates penumbra's 3D multibody
simulation capabilities. Several balls and blocks are pushed up a ramp.

![Blue boxes and orange balls lie in a heap on a grey ramp. A yellow paddle stands at its lower end with two boxes on top.](assets/gallery/rigid-bodies.jpg)

A reaction-diffusion simulation produces stripes and spots around the title.

![Reaction-diffusion stripes and spots around the title.](assets/gallery/demo.jpg)

</details>

## Features

- **Visuals.** Combine video, images, and 3D models. [Simulate](docs/simulations.md)
  water, sand, smoke, or collisions between objects. Create custom effects with
  [shaders](docs/shaders.md), small programs that run on your graphics card.
- **Motion tracking.** [Track a hand](docs/tracking.md) in a camera feed and make
  a shape on screen follow it.
- **Projection mapping.** Fit a projected image to the shape of an object
  [by hand](docs/mapping-without-camera.md),
  [face by face](docs/mapping-without-camera.md#many-surfaces-a-picture-for-each-face), with a
  [3D model](docs/mapping-without-camera.md#a-3d-model-of-the-object-model-mapping),
  or with a [camera scan](#projection-onto-objects-and-walls). Turn
  [screens in a room](docs/mapping-without-camera.md#screens-in-a-room-a-window-for-each)
  into windows onto one 3D scene.
- **Live control.** Change visuals with [music](#beat-tracking), a MIDI controller,
  a [lighting desk](docs/dmx.md), [OSC messages](docs/helpers.md#osc) from another
  app, or a [web page on your phone](docs/concepts.md#a-control-page-in-the-browser).
- **Shows.** [Set how long each scene runs](docs/concepts.md#shows) or switch scenes
  with a key press. [Show mode](docs/getting-started.md#show-mode) prevents accidental
  edits and can resume the show after a crash.
- **Automation.** Use [scripts](docs/control.md) or an
  [AI assistant such as Claude Code](docs/control.md#mcp-server) to build and run networks.

Hover over the node editor and press `Tab` to browse over 200 [node types](docs/reference/nodes.md).
To reuse an effect, select its nodes and press `Ctrl+G` to group them into a
[component](docs/concepts.md#components). The [library](library/README.md) includes
more than 70 ready-made components.

## Projection onto objects and walls

During a [scan](docs/scanning.md), a camera records patterns from each projector
so penumbra can tell where each pixel lands. You can then draw a grid over a crate
in the camera view. On the real crate, the grid stays aligned even where two
projections overlap.

On a wall, [blend the images and match colours](docs/helpers.md#blend-and-match)
to avoid a bright strip where the projections overlap.

Claude Code can guide you through the setup with the
[projection mapping skill](.claude/skills/projection-mapping/SKILL.md).

Two projectors light up the crates and pumpkin in this installation.
[Watch the video](https://www.youtube.com/watch?v=KsELIfs2M8Y).

[![Two photos of crates and a pumpkin. On the left, projected stripes bend around the pumpkin. On the right, a cyan grid follows each crate face and an orange grid wraps around the pumpkin.](assets/photos/scan.jpg)](https://www.youtube.com/watch?v=KsELIfs2M8Y)

## Beat tracking

**Live audio.** To make an image flash on each beat, connect a microphone input
(`audio.device_in`) to the beat tracker (`chan.beat_analysis`). The tracker
outputs named values called *channels*.

Connect your image to a `tex.level` node and select that node.
Click the [link button](docs/concepts.md#bindings)
beside `brightness` and choose the tracker's `tick` channel. Choose `low` instead
to make the image brighter as the bass gets louder.

**Audio files.** The `chan.beat_grid` node finds beats and sections in a song
before playback. Use them to time scene changes, as in
[Music synthwave](examples/music-synthwave/README.md).

The [beat-grid example](examples/beat-grid/README.md) compares both methods.
The [audio guide](docs/audio.md) covers setup and output channels.

## Untangling a messy network

When the connections get hard to follow, hover over the node editor and press `L`.
penumbra groups the nodes into columns so fewer connections cross each other.
You can then follow the flow of data from left to right.

Select two or more nodes first to move only those nodes. Press `Ctrl+Z` to undo.

![The curl-noise network before and after pressing L. Scattered nodes now form columns, and fewer connections cross each other.](assets/arrange.png)

## Inputs and outputs

Bring in video from a webcam, play a file, or capture a window. Send the result to
a projector, share it with another app, or [record video with sound](docs/recording.md).

<details>
<summary>Supported formats, devices, and protocols</summary>

| Files | What penumbra can open | What penumbra can save |
|---|---|---|
| Video | MP4, MOV, MKV, WebM, MXF, MPEG, GIF | H.264 in MP4 (CPU or NVIDIA GPU), ProRes 422, 422 HQ, or 4444 in MOV |
| Images | PNG, JPEG, TIFF, EXR, HDR, WebP, PSD and PSB layers | PNG snapshots |
| 3D models | OBJ with MTL, STL, glTF/GLB, FBX 7.x (binary or ASCII, including animation and skinning) | OBJ, STL, GLB |
| Tables | CSV, TSV, plain text | CSV, TSV |
| [Audio](docs/audio.md) | WAV, FLAC, MP3, Ogg, AAC | WAV |

Supported video input codecs include H.264, HEVC, ProRes, DNxHR, VP9, AV1, and HAP.

| Devices and connections | What penumbra receives | What penumbra sends |
|---|---|---|
| Displays and projectors | [Screen or window capture](docs/screen.md) | Full screen or part of a display |
| [Cameras and capture cards](docs/camera.md) | Live video via Windows Media Foundation | — |
| [Audio devices](docs/audio.md) | Sound from a microphone or audio interface | Sound to speakers, headphones, or an audio interface |
| [Spout](docs/spout.md) | Images from another app on the same Windows PC | Images to another app on the same PC |
| [NDI®](docs/ndi.md) | Video and audio over a network | Video and audio over a network |
| [Lighting](docs/dmx.md) | Commands from a lighting desk via Art-Net or sACN (E1.31) | Lighting controls via Art-Net, sACN, Enttec Open DMX USB, or DDP |
| [MIDI](docs/concepts.md#midi-controllers) | Controller input and tempo from a MIDI clock | MIDI messages |
| [OSC](docs/helpers.md#osc) | Control messages over UDP | Control messages over UDP |
| [Pro DJ Link](docs/dj-link.md) | Tempo, beat, and bar from Pioneer and AlphaTheta players and mixers | — |
| Desktop controls | Mouse, keyboard, 3Dconnexion SpaceNavigator | — |
| [HTTP and WebSocket](docs/concepts.md#a-control-page-in-the-browser) | Control messages from a browser or another app in JSON format | — |
| [Web data](docs/web-data.md) | JSON, CSV, plain text | — |
| [TCP, UDP, serial ports](docs/serial-udp-tcp.md) | Numbers and text from sensors or other programs | Lines of text, JSON, or raw bytes |
| [Control channel](docs/control.md) | JSON commands from a program on the same computer | JSON replies |

</details>

## Download (Windows)

You need a graphics card that supports DirectX 12 or Vulkan.

1. Open the [latest release](https://github.com/alexanderalber/penumbra/releases/latest).
   Under **Assets**, download the file ending in `-windows-x64.zip`.
2. Extract the zip and double-click `penumbra.exe`. Windows may show a warning
   because the executable is unsigned.

On first launch, penumbra opens the demo. Click the `/show` node to see the result.
The demo and bundled [examples](examples/README.md) reset when you reopen them.
To keep your edits, click the folder icon and choose **Save copy as**.

## Download (macOS)

The macOS version is a preview for Macs with Apple silicon. It has no
camera input, screen capture or Spout yet.

1. Open the [latest release](https://github.com/alexanderalber/penumbra/releases/latest).
   Under **Assets**, download the file ending in `-macos-arm64.dmg`.
2. Open it and drag penumbra onto the Applications folder.
3. Open penumbra. macOS blocks it the first time because the app is not notarized by Apple.
   Go to **System Settings > Privacy & Security**, scroll down and click **Open Anyway**.

## Optional software

To run [Python scripts](docs/scripts.md) inside a node, install
Python 3.12 or newer. Add NumPy for scripts that work with images or 3D models.
To send or receive video and audio over [NDI](docs/ndi.md), install the NDI Runtime.

## Documentation

[Getting started](docs/getting-started.md) shows you how to make an image pulse
once a second. You only need one screen.
The [documentation](docs/README.md) includes a [glossary](docs/glossary.md),
a [node reference](docs/reference/nodes.md), and a [command reference](docs/reference/commands.md).

The [manual](https://alber.me/penumbra/) puts the guides and both references on one page
with a search box. Click `?` on a node to open its entry in the offline copy.

## Compared with TouchDesigner

TouchDesigner calls its building blocks *operators*. To find a similar node in
penumbra, hover over the editor, press `Tab`, and type an operator name such as
`noise top`.

| Data or object | Images | Signals | Tables | 3D shapes | Materials | Components | Points |
|---|---|---|---|---|---|---|---|
| TouchDesigner | TOP | CHOP | DAT | SOP | MAT | COMP | POP |
| penumbra | `tex` | `chan` | `table` | `geo` | `mat` | `comp` | `pts` |

penumbra can't open `.toe` or `.tox` files and doesn't support the TouchDesigner Python API.
TouchDesigner's `toeexpand` tool can export a network as text. Claude Code can use
that text and the [porting guide](.claude/skills/port-from-touchdesigner/SKILL.md)
to rebuild the network in penumbra.

<details>
<summary>Current limitations and differences</summary>

- **Scripting.** Run Python in a script node and [link its output](docs/concepts.md#bindings)
  to a setting. You can't type Python expressions directly into settings.
- **Shaders and plugins.** Write shaders in WGSL. penumbra doesn't support GLSL,
  VST audio plugins, or a C++ plugin API.
- **Controls.** Use buttons and sliders on nodes or a custom web page. There is no
  equivalent to Panel COMPs.
- **Shows.** The `chan.sequence` node plays a list of scenes in order.
  There is no timeline or keyframe editor.
- **3D modelling.** Create basic shapes and 3D text. Move, rotate, resize, or combine
  models and display many copies of the same model.
- **Hardware and sync.** penumbra doesn't support depth cameras, Leap Motion, or
  timecode via LTC or MTC.
- **Streaming.** There are no built-in outputs for RTMP, SRT, or WebRTC.

</details>

## Scope

penumbra focuses on live installations and projection mapping. Until version 1.0,
you may need to update existing projects when you install a new version.

Each [project folder](docs/concepts.md#the-project-directory) contains a plain text
file called `project.ron`. It lists the nodes, their settings, and the connections
between them. You can edit it in a text editor. penumbra reloads it when you save.

## Building from source

Install Rust 1.95 or newer. On Windows, the Microsoft C++ (MSVC) toolchain also
requires the Visual Studio Build Tools.

Open a terminal in the folder containing this README and `Cargo.toml`. Run the
following command to build and start penumbra. The first build downloads dependencies.

```sh
cargo run -p penumbra --release
```

On Windows, `cargo xtask dxc` installs Microsoft's shader compiler alongside
penumbra. This shortens the wait when you first use a new effect. The Windows
download already includes the compiler.

## How this is built

penumbra is written in Rust and uses egui for the editor and wgpu for rendering.
Claude Code writes most of the code. The developers review it and test it on real
hardware and in live shows. [ARCHITECTURE.md](ARCHITECTURE.md) describes the codebase.

## Acknowledgements

The [storytold](https://github.com/storytold) apps inspired penumbra's command
interface and the option to run projects without opening a window. penumbra uses
[craft-libs](https://github.com/storytold/craft-libs), `effectcraft-text`, and
the `filmcraft-*` libraries. penumbra is an independent project and is not affiliated with
the storytold team.

The FBX reader draws on format descriptions from
[ufbx](https://github.com/ufbx/ufbx) by Samuli Raivio and
[fbxcel](https://github.com/lo48576/fbxcel) by YOSHIOKA Takuma.

`chan.beat_grid` uses the [Beat This!](https://github.com/CPJKU/beat_this) model
by Francesco Foscarin, Jan Schlüter, and Gerhard Widmer (JKU Linz).
The trained model and its MIT licence are in `assets/models/`.

## Contributing

Issues and pull requests are welcome, especially for hardware we can't test ourselves.
For changes larger than a bug fix, please open an issue first.
The licence terms below apply to contributions.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in penumbra, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or conditions.

One exception: the song in `examples/music-synthwave/song.mp3` is by Krzna, used with the producer's
permission, and not under these licenses. See
[its license note](examples/music-synthwave/MUSIC-LICENSE.md).

The people in `examples/silhouette-wake` and `examples/projection-people` come from Microsoft's
Rocketbox library, under the MIT license. Its text is beside the files in each folder.

## Disclaimer

penumbra is an independent project, not affiliated with, endorsed by or connected to
Derivative Inc. TouchDesigner is a trademark of Derivative Inc. Mentions of TouchDesigner in
this repository only describe where an idea came from or how penumbra differs. NDI® is a
registered trademark of Vizrt NDI AB.
