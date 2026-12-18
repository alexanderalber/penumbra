# penumbra

penumbra is a free, open-source alternative to TouchDesigner for live visuals. You connect
nodes to project images onto objects, track movement in a camera feed or control an
installation with sound, DMX or OSC. The network keeps running while you edit it.

penumbra implements a subset of TouchDesigner's features. It can't open `.toe` or `.tox`
files and doesn't support the TouchDesigner Python API. The nodes have different names.
If you know the TouchDesigner operator name, type it in the add dialog to find a similar node.

- **[Projection mapping](#projection-onto-objects-and-walls).** Point a camera and one or more
  projectors at the scene and run a scan. You can then place content on individual surfaces.
  penumbra aligns the projected images and blends them where they overlap.
- **Live input.** Combine images, 3D scenes, audio, camera feeds, DMX and OSC in one network.
  You can [track the beat](#beat-tracking) from audio alone or track blobs in a camera feed.
- **Automation.** Every action in the app is available as a command over a local JSON control
  channel. A script or Claude Code can build, edit and run a network and capture the output.
  `penumbra-cli mcp` makes the same commands available to MCP clients.
- **[Porting TouchDesigner projects](#compared-with-touchdesigner).** Claude Code can rebuild
  a TouchDesigner project as a penumbra network. The projects we've ported so far took
  5 to 10 minutes each.
- **Project files.** You can edit the network in a text editor and review changes with a diff.
- **Licence.** You can use penumbra under either MIT or Apache-2.0.

![The curl-noise network on the left, with notes beside the nodes. The selected shader's parameters and the rendered image appear on the right.](assets/screenshot.png)

**Status:** penumbra is still in development and already in use for live installations.
Expect [breaking changes](#scope) before 1.0. You can download the current version from
the [releases page](https://github.com/alexanderalber/penumbra/releases/latest).

## Features

The [node reference](docs/reference/nodes.md) lists over 200 built-in node types, including
component inputs and outputs. The wires between nodes carry one of eleven kinds of data.
For example, a `tex` wire carries an image and a `chan` wire carries named channels of
numbers. You can use a channel to control a parameter, such as the brightness of an image.

### Images and simulation

- **Images (`tex`).** Generate noise, gradients, text and shapes, or load images, PSD layers
  and video. You can scrub through a video with a channel or use image files to store data
  such as maps, positions and normals.
- **Image processing.** Adjust levels, hue, saturation and value. Apply blur, edge detection,
  displacement, lookup tables, thresholds, chroma keying, mattes and compositing. You can
  define [palettes and colormaps](docs/concepts.md#palettes) by name and write shaders in WGSL.
- **Motion and feedback.** You can feed an image back into the network or cache a series of
  frames. With `tex.time_machine`, a map selects a past frame for each pixel independently.
- **2D simulations.** Simulate fluid flow, water, sand and snow. The
  [liquid example](examples/liquid/README.md) shows how water and sand move around obstacles.
- **Volumes (`vol`).** `vol.smoke` simulates smoke and burning fuel in a 3D box with up to
  64 emitters. `tex.render_volume` renders the result, as in the
  [smoke example](examples/smoke/README.md).
- **Particles (`pts`).** Store and update points on the GPU. The
  [particles example](examples/particles/README.md) uses `pts.particles` to emit sparks from
  the letters of a word.
- **Rigid bodies (`bodies`).** `physics.rigid_bodies` simulates how boxes, balls and the
  convex hulls of 3D models fall, collide and pile up. Use a table or a tracker to move an
  obstacle through the pile. Force fields can attract the bodies, blow them sideways or
  spin them around. You can also trigger a sudden impulse or use springs to pull the bodies
  into a [pattern](examples/rigid-bodies/README.md).

### 3D and projection mapping

- **Geometry (`geo`).** Import OBJ, STL, glTF and FBX models or create primitives and solid
  3D text. Texture projections can be planar, cylindrical, spherical or box-shaped. A table
  or texture can specify where to draw tens of thousands of instances on the GPU.
- **Rendering.** Choose materials (`mat`) for Phong shading, physically based rendering (PBR),
  wireframes or occlusion. Lighting (`light`) includes ambient, directional, point, spot and
  environment lights. The renderer supports shadows, transparency and ambient occlusion.
  Cameras (`view`) can use perspective, orthographic or calibrated projection. To preview
  a mapping before you go on site, aim a virtual projector at a 3D model of the room.
- **Projector outputs.** Assign an output to a whole display or part of one, for example
  with a 4K splitter. penumbra recognises displays when you reconnect them. You can show test
  patterns on all projectors at once or preview the output in a desktop window.
- **[Mapping without a camera](docs/mapping-without-camera.md).** Adjust the corners of an
  image, warp it with a mesh, soften the edges or draw masks. If you have a
  [3D model](docs/mapping-without-camera.md#a-3d-model-of-the-object-model-mapping), select
  corners on the model and move a projected crosshair to the corresponding corners on the object.
- **[Scanning](docs/scanning.md).** A camera records structured light patterns from each
  projector. The scan lets you align and blend projections side by side or on top of each
  other. You can group the detected faces of objects into regions by clicking on them, or
  turn a scan of a relief panel into a height map. Camera measurements also let you
  [match colour and brightness](docs/helpers.md#blend-and-match) across projectors.
- **Shapes.** Draw shapes or trace them from a mask or labelled image and edit the outlines
  by hand. Each shape can have its own colour and phase in a pulse, chase or ripple effect.
- **[Content library](library/README.md).** The add dialog offers over 70 components,
  including effects you can apply to any scanned scene and interchangeable scenes and
  elements for music visuals.

### Inputs and controls

- **Camera.** Capture video from webcams and capture cards, reduce noise, calculate optical
  flow and track blobs. Each tracked blob keeps its ID as it moves.
- **Audio (`audio`).** Analyse live input or an audio file for loudness, frequency bands,
  onsets and [beats](#beat-tracking). The spectrum is also available as a texture. For files,
  you can identify beats, bars and sections in advance and generate a visual arrangement.
  Channels can play instruments and drones. Audio effects include a filter and room reverb.
  A limiter caps the output. You can record audio to WAV or include it in a video.
- **Channels (`chan`).** Generate signals with low-frequency oscillators or noise. Apply
  arithmetic, filters and envelopes, integrate or differentiate a signal, or keep a history
  of its values. You can merge channels, select individual ones and drag a wire onto a
  parameter to control it.
- **Controls.** Use buttons and sliders on nodes, a mouse, a keyboard, a 3D mouse or a
  [control page](docs/concepts.md#a-control-page-in-the-browser) on your phone. Use MIDI learn or
  OSC learn to bind a parameter to the next control you move.
- **Python.** A script node runs CPython 3.12 or later and retains state between frames.
  It can read channels, text tables (`table`) and images, and output channels, a table,
  an image and a mesh.

### Editing and running a show

- **Editor.** [Arrange nodes automatically](#arranging-a-network), undo edits, inspect the
  change log, copy and paste nodes or add notes to the canvas. You can change a node's type
  and keep its connections. The add dialog recognises TouchDesigner names and file extensions.
  Click `?` on a node to open its entry in the [manual](docs/penumbra.html).
- **Components.** Package a network as a single node, choose which parameters to expose and
  save the component in a library.
- **Sequences.** Each step in `chan.sequence` specifies what to show, for how long and how to
  make the transition. A step can wait for a GO signal from a key, a button or OSC.
  `tex.sequence` blends the images and evaluates only the inputs currently on screen.
- **Show mode.** Lock the project to prevent accidental edits. If the editor fails or the
  GPU device is lost, penumbra can restart and resume at the current cue. It stops trying
  after three restarts in ten minutes.
- **Reliability.** If a node fails, it displays an error while the rest of the network keeps
  running. Feedback loops and caches can survive a restart. On Windows, you can check for
  settings that might interfere with a show, such as Game Bar, notification banners and
  duplicate displays, then change them temporarily and restore them afterwards.
- **Performance.** Idle nodes release video memory. You can monitor GPU load, memory use
  and temperature. Use `cook.profile` to see how much time each node takes per frame.
- **Export.** Record video with sound (`out.video`), save tables as CSV or TSV (`out.table`)
  and export geometry as OBJ, STL or GLB (`out.mesh`).
- **Automation.** A headless script can run commands and capture a node's output or the
  editor window. We generated all the rendered images in this README with
  `python tools/gallery.py`.

## Inputs and outputs

| Interface or format | Input | Output | Details |
|---|---|---|---|
| Displays, projectors | | Yes | Full screen or a region of a display |
| Camera, capture card | Yes | | Media Foundation (UVC webcams, Elgato Cam Link and similar devices) |
| Video files | Yes | Yes | Reads MP4, MOV, MKV, WebM, MXF and MPEG with H.264, HEVC, ProRes, DNxHR, VP9, AV1 or HAP. Also reads GIF. Writes H.264 to MP4 (CPU or NVIDIA GPU) and ProRes 422, 422 HQ or 4444 to MOV. |
| Image files | Yes | Snapshots | Reads PNG, JPEG, TIFF, EXR, HDR, WebP and other formats, including individual PSD and PSB layers. You can save a PNG snapshot of any node. |
| 3D files | Yes | Yes | Reads OBJ with MTL, STL, glTF/GLB and FBX (7.x binary and ASCII, including animation and skinning). Writes OBJ, STL and GLB. |
| Text tables | Yes | Yes | Reads and writes CSV and TSV. Also reads plain text, one line per row. |
| Audio | Yes | Yes | Uses WASAPI in shared mode on Windows. Plays WAV, FLAC, MP3, Ogg and AAC files and can synchronise audio with video. A limiter caps output at -1 dBFS. Records to WAV. |
| Spout | Yes | Yes | Shares textures with other programs on the same machine. |
| NDI® | Video and audio | Video and audio | Requires the NDI runtime. |
| Screen, windows | Yes | | Captures a monitor or a window selected by title via Windows.Graphics.Capture. |
| DMX over USB | | Yes | Enttec Open DMX USB, one universe |
| Art-Net | Yes | Yes | |
| sACN (E1.31) | Yes | Yes | |
| DDP | | Yes | Pixel controllers such as WLED |
| OSC | Yes | Yes | Uses UDP. OSC learn binds a parameter to the address of the next message. |
| HTTP, WebSocket | Yes | | Accepts JSON from a browser or another program. Serves the project's control page or a built-in one. |
| Mouse, keyboard | Yes | | Tracks the pointer anywhere on the desktop. Reads keys while a penumbra window has focus. |
| 3D mouse | Yes | | A 3Dconnexion SpaceNavigator also controls the 3D viewer. No vendor driver is required. |
| Control channel | Yes | Yes | All app commands are available as newline-delimited JSON over TCP on localhost. |
| MIDI | Yes | Yes | Select a device by name. Each control has its own channel. MIDI learn binds a parameter to the next control you move. MIDI clock supplies the tempo. penumbra reconnects automatically when you plug the device back in. |
| TCP, UDP, serial ports | Yes | Yes | `chan.data_in` reads numbers and text. `out.data` sends channels and table rows as lines, JSON or bytes. |
| Pro DJ Link | Yes | | Reads tempo, beat and bar from Pioneer and AlphaTheta players and mixers. |
| Depth cameras | No | No | Kinect, RealSense and ZED are unsupported. |

## Compared with TouchDesigner

If you're used to TouchDesigner, these node families are roughly equivalent.

| TouchDesigner | TOP | CHOP | DAT | SOP | MAT | COMP | POP |
|---|---|---|---|---|---|---|---|
| penumbra | `tex` | `chan` | `table` | `geo` | `mat` | `comp` | `pts` |

penumbra has fewer operators in each family. To port a project, you need to rebuild the
network. With the [porting skill](.claude/skills/port-from-touchdesigner/SKILL.md), Claude
Code uses TouchDesigner's `toeexpand` to extract a text description of the `.toe` file.
It recreates the network with penumbra nodes, translates GLSL shaders to WGSL and adapts
the Python code. You can give it a screenshot of the original to compare with the result.

### Current limitations

Some of these features are planned. Others fall outside the project's [scope](#scope).

- penumbra has no support for LTC or MTC timecode, VST plugins, depth cameras or tracking
  devices such as Leap Motion.
- Python runs in script nodes. To control a parameter, bind it to a channel. You can't
  enter a Python expression directly in the parameter field.
- There is no equivalent of TouchDesigner's Panel COMPs. Buttons and sliders appear on
  their nodes. Mark them `show` to make them available on the locked show screen.
  For custom controls on a phone, put a web page in the project's `www` folder.
- Shows run as a sequence of steps (`chan.sequence`). There is no timeline or keyframe editor.
- Geometry modelling is limited to primitives, 3D text, transforms, merging and instancing.
  The rigid-body solver has no joints.
- There are no built-in nodes for outgoing web requests or streaming via RTMP, SRT or WebRTC.
- Shaders use WGSL. There is no GLSL support or C++ plugin API.

### Other differences

- The network is stored in plain text files (RON). You can review diffs and edit the files
  by hand. penumbra reloads the project when the files change on disk.
- The control channel lets you automate even mouse clicks, screenshots and editor layout.
- You can scan objects with a camera, map the projections and apply effects from the
  library without leaving penumbra.
- penumbra has no licence tiers or resolution limits.

## Scope

The developers use Claude Code to build penumbra. You can build a scene the same way by
describing it to Claude Code and letting it create the network. This workflow influenced
which nodes we included. For example, penumbra has relatively few logic nodes. For more
complex logic, we find it quicker to have Claude Code write a short Python script than
to wire up the equivalent network by hand.

We don't aim to reproduce every TouchDesigner feature. We plan to add features over the
first few months, but only if a small team can maintain them. Support for
hardware we don't own, such as depth cameras, depends on contributions from people who
can test it.

There will be breaking changes before 1.0. Release notes list every rename. If an update
breaks a project, Claude Code can usually repair it by editing the text files.

Our goal is for shows to run faster and more reliably in penumbra than in TouchDesigner.
We also want to support workflows such as structured light scanning that TouchDesigner
doesn't offer out of the box.

The project's founder used TouchDesigner for almost six years and has used penumbra
exclusively since version 0.2. The plan is to maintain penumbra for a long time.

## Projection onto objects and walls

You place the content once, in the camera image. For example, you can draw a grid over
the front of a crate. If two projectors cover that crate, the grid should line up even
where the projections overlap.

To work out where to project each part of the grid, penumbra first runs a scan. Each
projector displays a series of stripes while a camera records the scene. The recordings
show where each visible projector pixel lands in the camera image. `scan.scene` identifies
objects and flat faces. With `scan.regions` you can group faces that should display the
same content.

These photos show a Halloween installation with two projectors. Click to watch the video.

[![Two photos of crates and a pumpkin. On the left, projected stripes bend around the pumpkin. On the right, a cyan grid follows each crate face and an orange grid wraps around the pumpkin.](assets/photos/scan.jpg)](https://www.youtube.com/watch?v=KsELIfs2M8Y)

On a wall, you can combine three projections into one image. The scan determines how much
each projector contributes where the images overlap. Camera measurements let you match
colours across projectors. A flat-field correction evens out brightness across the wall.

The [scanning guide](docs/scanning.md) describes the process from setup to projection.
The [projection mapping skill](.claude/skills/projection-mapping/SKILL.md) gives Claude Code
step-by-step instructions for the same process.

## Gallery

Each picture comes from a project that ships with penumbra.

In [curl-noise](examples/curl-noise/README.md), shaders simulate 65,536 particles moving
through a curl-noise field. The renderer uses instancing to draw each particle as a stick
pointing in the direction of travel. The colours come from the `magma` colormap.
The screenshot at the top of this page shows the network. The example was inspired by
threedashes' video ["TouchDesigner _03 Curl Noise"](https://www.youtube.com/watch?v=DkSwEY-m9GA).

![Purple, pink and pale yellow sticks swirl in a flow field.](assets/gallery/curl-noise.jpg)

In [music-synthwave](examples/music-synthwave/README.md), a glider flies between wireframe
blocks and lamps towards a striped sun. The scene moves in time with the music. One command
generates the arrangement for the whole song from the detected beats and sections.

![A wireframe glider flies between rows of paper lamps towards a striped sun under a purple nebula. Flight instruments appear over the scene.](assets/gallery/music-synthwave.jpg)

In [projection-room](examples/projection-room/README.md), you can preview a projection
in a 3D room with a stained-glass panel, a cube and a chrome ball. A virtual projector,
two spotlights and an environment light illuminate the room.

![A projected title on the back wall of a room with a cube and a chrome ball. Sunlight through a side window casts the colours of a stained-glass panel onto the wall.](assets/gallery/projection-room.jpg)

In [liquid](examples/liquid/README.md), gusts of wind bend three streams of water as they
flow over the word "penumbra" and drain through a gap in a basin. Sand piles up on a shelf
to the right.

![Three streams of water flow over grey letters into a basin and drain through a gap in its floor. Sand spills off a shelf on the right.](assets/gallery/liquid.jpg)

[Liquid-bodies](examples/liquid-bodies/README.md) combines two simulations. Boxes and balls
from the rigid-body solver displace water as they sink to the bottom of a pool. A rotating
bar stirs the water.

![Orange boxes and yellow balls sink through a turbulent blue pool, leaving air pockets and spray. A pale bar turns underwater on the right.](assets/gallery/liquid-bodies.jpg)

In [smoke](examples/smoke/README.md), three emitters inject smoke, heat and fuel into a
3D box. The hottest parts glow. You can change the colours in `/colors`.

![Three columns of pale yellow flame turn pink and fade into purple smoke against a black background.](assets/gallery/smoke.jpg)

[Raymarch](examples/raymarch/README.md) uses ray marching to draw a tunnel, melting shapes
and a fractal. All three scenes respond to music.

![A glowing pink and orange fractal sphere surrounded by intricate rings against a black background.](assets/gallery/raymarch.jpg)

In [particles](examples/particles/README.md), wind carries glowing sparks up from the
letters of "penumbra". Curl noise makes the sparks swirl. Each leaves a short trail.

![Golden sparks rise from the word "penumbra" and drift to the right against a dark background.](assets/gallery/particles.jpg)

The demo opens the first time you run penumbra. A reaction-diffusion simulation produces
stripes and spots around the title.

![Reaction-diffusion stripes and spots around the title.](assets/gallery/demo.jpg)

## Beat tracking

**Live audio.** `chan.beat_analysis` estimates the tempo, beat and bar directly from the
audio. You don't need to tap in the tempo or supply an external clock. With a clear beat,
the tracker usually locks on 4 to 6 seconds after the music starts. It follows tempo
changes and can keep time through a breakdown. It estimates the first beat of each bar
from changes in the sound. If every beat sounds alike, it may pick the wrong one.

You can bind any of these channels to a parameter.

- `beat` rises from 0 towards 1 and resets to 0 on each beat. `bar` does the same over a bar.
- `tick` is 1 for a single frame on each beat while the tracker has a reliable
  beat estimate or can briefly maintain one through a break.
  Use it to flash an image on the beat. If the projection appears late, increase `offset`
  to advance the beat and bar by the projector's delay in milliseconds.
- `bar_beat` counts beats from zero. In 4/4 time the values are 0, 1, 2 and 3.
- `bpm` gives the tempo and `confidence` indicates how clearly the rhythm repeats at that tempo.
- `level` measures overall loudness. `low`, `mid` and `high` measure loudness in each
  frequency band. `onset` signals the start of a sound. `kick` does the same for the low band.

The node also outputs a spectrum. For a sound check, you can inspect the meters in the
viewer, project them or overlay them on the show as a texture.
[Audio](docs/audio.md) explains how the tracker works.

**Audio files.** `chan.beat_grid` uses the [Beat This!](https://github.com/CPJKU/beat_this)
model on the CPU to analyse a file in advance. During playback it reads the results at the
current playback position. This avoids the 20 to 30 ms delay in the live tracker's level
and onset measurements. The [beat-grid example](examples/beat-grid/README.md) runs both
trackers on the same music.

In a DJ mix, the model may mark the start of a bar after just one or two beats. To estimate
where bars begin, penumbra looks for a repeating pattern over 64 beats. In
[one two-hour mix](docs/audio.md#beats-of-a-sound-file), the proportion of four-beat bars
rose from 79% to 98% after this adjustment. A bar can have the right length and still
start on the wrong beat.

**Arranging a show.** `chan.beat_grid` also identifies tracks and sections in the file.
`beats.cues` turns each section into a step in `chan.sequence`. `beats.arrange` writes a
table with one row per section specifying what to show. The [library](library/README.md)
includes a synthwave scene, a tunnel, a valley at night and elements you can swap between
scenes. The [music-synthwave example](examples/music-synthwave/README.md) uses this approach
for an entire song.

## Arranging a network

Press L over the node editor to lay the network out. Columns follow the data flow. Within a
column, nodes are ordered so that wires cross as little as possible. Wires are routed around
nodes and kept apart from each other. With two or more nodes selected, only the selection
moves. Ctrl+Z undoes the layout.

![The curl-noise example before and after arranging](assets/arrange.png)

## Download (Windows)

You need a graphics card with DirectX 12 or Vulkan.

1. Download the zip from the [latest release](https://github.com/alexanderalber/penumbra/releases/latest)
   (under "Assets", `penumbra-...-windows-x64.zip`).
2. Extract the zip anywhere and double-click `penumbra.exe`. The first time you run penumbra,
   it opens a demo project. On subsequent launches it reopens your last project.

The program is unsigned. If Windows displays "Windows protected your PC", click "More info",
then "Run anyway". The zip includes the [examples](examples/README.md), the content library
and the documentation.

Two features require additional software.

- The [script node](docs/scripts.md) requires Python 3.12 or newer. Install NumPy as well
  if your scripts work with images or meshes.
- The two [NDI nodes](docs/ndi.md) require the NDI runtime.

## Building from source

```
cargo run -p penumbra
```

With no arguments, penumbra opens your last project or the demo if you haven't opened a
project yet.

You need Rust 1.95 or newer (`rust-version` in `Cargo.toml`). On Windows, Rust's MSVC
toolchain also requires the Visual Studio Build Tools. `rustup` offers to install them.
The first build needs internet access because Cargo fetches specific Git revisions of
`craft-libs`, `filmcraft` and `effectcraft`. You can build without Python or the NDI SDK.

**Shader compilation on Windows.** Run `cargo xtask dxc` to put Microsoft's shader compiler
(`dxcompiler.dll`) alongside the debug and release builds. The release zip already includes
it. Without it, penumbra uses the older FXC compiler. Compilation can take several times
as long, delaying the first frame of a new node by seconds.

### Development commands

| Command | When to use it |
|---|---|
| `cargo xtask ci` | Run before each commit. Checks formatting, runs Clippy and tests, runs Clippy for Linux and checks dependency rules and third-party notices. |
| `cargo xtask slow` | Run before a release. The `chan.beat_grid` tests that run the neural network and the long liquid simulations on a software GPU take several minutes. |
| `cargo xtask docs` | Regenerate the reference from the node and command definitions. |
| `cargo xtask bless` | Update the reference images after an intentional change to rendering. |
| `cargo xtask dist` | Build the release zip. |

## How this is built

penumbra is written in Rust and uses egui for the editor and wgpu for rendering. Claude Code
writes most of the code. The developers direct the work, review the code and test it on
real hardware, including projectors and cameras, and in live shows.

A node error during a show should leave the rest of the network running. To reduce the
risk of a crash, the workspace lints reject `unwrap`, `expect`, `panic`, `unreachable` and
indexing that can panic. Tests are exempt. We also test how the program handles malformed
input from files, network connections and hardware. Rendering tests compare the output
with reference images.

Automated checks enforce the dependency rules. For example, `core` and `graph` can't depend
on wgpu or egui, and no layer below `ui` can depend on egui. Small modules isolate the
`unsafe` code that interfaces with Windows, the graphics driver, the NDI runtime and Python.
The Windows build compiles no C or C++. penumbra loads the optional NDI runtime and Python
at run time.

The public Git history starts in October 2026, when penumbra moved to its own public
repository. Earlier work is in a private archive.
[ARCHITECTURE.md](ARCHITECTURE.md) describes how the code is organised.

## Documentation

Start with [Getting started](docs/getting-started.md) and the [glossary](docs/glossary.md).
The [documentation](docs/README.md) includes a reference for every
[node](docs/reference/nodes.md) and [command](docs/reference/commands.md).
You can also read the full manual on [one page](docs/penumbra.html). Click `?` on a node
to open the manual at that node's entry.

## Acknowledgements

penumbra borrows several conventions from the [storytold](https://github.com/storytold)
apps, including photocraft, effectcraft and filmcraft. Even its former name, lumencraft,
followed their naming convention. Like those apps, penumbra exposes every action as a
command, provides a JSON control channel and supports headless snapshots. The rule against
panics and the practice of running `cargo xtask ci` before each commit also come from
these projects.

penumbra uses several [craft-libs](https://github.com/storytold/craft-libs) crates.
`craft-image-codecs` and `craft-psd` read images and PSD layers. `craft-video` and
`craft-audio` handle recording. penumbra also uses `effectcraft-text` for text and the
`filmcraft-*` crates for video. penumbra is an independent project and is not affiliated
with the storytold team.

The FBX reader draws on the format descriptions in [ufbx](https://github.com/ufbx/ufbx)
(Samuli Raivio) and [fbxcel](https://github.com/lo48576/fbxcel) (YOSHIOKA Takuma).
We test it with files from ufbx.

`chan.beat_grid` detects beats and downbeats with [Beat This!](https://github.com/CPJKU/beat_this)
by Francesco Foscarin, Jan Schlüter and Gerhard Widmer (Institute of Computational Perception,
JKU Linz). Their paper, "Beat This! Accurate Beat Tracking Without DBN Postprocessing",
appeared at ISMIR 2024. penumbra uses its own inference code with the published model
weights. The weights and their MIT licence are in `assets/models/`.

## Contributing

Issues and pull requests are welcome. We particularly appreciate contributions from people
who can test hardware we don't have, such as a Kinect. For anything larger than a bug fix,
please open an issue first so we can agree on the scope before you start work.
The licence terms below apply to contributions.

## License

Licensed under either of [Apache License, Version 2.0](LICENSE-APACHE) or
[MIT license](LICENSE-MIT) at your option. Unless you explicitly state otherwise, any
contribution intentionally submitted for inclusion in penumbra, as defined in the Apache-2.0
license, shall be dual licensed as above, without any additional terms or conditions.

One exception: the song in `examples/music-synthwave/song.mp3` is by Krzna, used with the producer's
permission, and not under these licenses. See
[its license note](examples/music-synthwave/MUSIC-LICENSE.md).

## Disclaimer

penumbra is an independent project, not affiliated with, endorsed by or connected to
Derivative Inc. TouchDesigner is a trademark of Derivative Inc. Mentions of TouchDesigner in
this repository only describe where an idea came from or how penumbra differs. NDI® is a
registered trademark of Vizrt NDI AB.
