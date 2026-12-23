# penumbra

penumbra is a free, open-source alternative to TouchDesigner for live visuals. You connect
nodes to project images onto objects, track movement in a camera feed or control an
installation with sound, DMX or OSC. The network keeps running while you edit it.

![The curl-noise network on the left, with notes beside the nodes. The selected shader's parameters and the rendered image appear on the right.](assets/screenshot.png)

[Download](https://github.com/alexanderalber/penumbra/releases/latest) ·
[Getting started](docs/getting-started.md) · [Examples](examples/README.md) ·
[Documentation](docs/README.md) · [Coming from TouchDesigner](#compared-with-touchdesigner)

penumbra is already in use for live installations. Expect [breaking changes](#scope) before 1.0.
There are no licence tiers or resolution limits. Choose either [MIT or Apache-2.0](#license).

## Gallery

These projects ship with penumbra. Open any of them to see how the effect works.

| [Music synthwave](examples/music-synthwave/README.md) | [Liquid bodies](examples/liquid-bodies/README.md) |
|---|---|
| ![A wireframe glider flies between rows of paper lamps towards a striped sun under a purple nebula. Flight instruments appear over the scene.](assets/gallery/music-synthwave.jpg) | ![Orange boxes and yellow balls sink through a turbulent blue pool, leaving air pockets and spray. A pale bar turns underwater on the right.](assets/gallery/liquid-bodies.jpg) |
| The scene changes with the music. One command generates the visual arrangement from the song's beats and sections. | Boxes and balls displace water as they sink to the bottom of a pool. A rotating bar stirs the water. |

| [Smoke](examples/smoke/README.md) | [Projection room](examples/projection-room/README.md) |
|---|---|
| ![Three columns of pale yellow flame turn pink and fade into purple smoke against a black background.](assets/gallery/smoke.jpg) | ![A projected title on the back wall of a room with a cube and a chrome ball. Sunlight through a side window casts the colours of a stained-glass panel onto the wall.](assets/gallery/projection-room.jpg) |
| Three emitters inject smoke, heat and fuel into a 3D box. The hottest parts glow. | A virtual projector illuminates a model of a room. You can try out a mapping before you go on site. |

<details>
<summary>More examples (curl noise, liquid, rigid bodies and the demo)</summary>

In [curl-noise](examples/curl-noise/README.md), shaders simulate 65,536 particles moving
through a curl-noise field. The renderer uses instancing to draw each particle as a stick
pointing in the direction of travel. The colours come from the `magma` colormap.
The screenshot at the top of this page shows the network. The example was inspired by
threedashes' video ["TouchDesigner _03 Curl Noise"](https://www.youtube.com/watch?v=DkSwEY-m9GA).

![Purple, pink and pale yellow sticks swirl in a flow field.](assets/gallery/curl-noise.jpg)

In [liquid](examples/liquid/README.md), gusts of wind bend three streams of water as they
flow over the word "penumbra" and drain through a gap in a basin. Sand piles up on a shelf
to the right.

![Three streams of water flow over grey letters into a basin and drain through a gap in its floor. Sand spills off a shelf on the right.](assets/gallery/liquid.jpg)

In [rigid-bodies](examples/rigid-bodies/README.md), 25 balls and 50 boxes fall out of the air
and pile up on a ramp. A paddle shoves the heap up the ramp. Then a spring pulls every body
back to its place in the air.

![Blue boxes and orange balls lie in a heap on a grey ramp. A yellow paddle stands at its lower end with two boxes on top.](assets/gallery/rigid-bodies.jpg)

The demo opens the first time you run penumbra. A reaction-diffusion simulation produces
stripes and spots around the title.

![Reaction-diffusion stripes and spots around the title.](assets/gallery/demo.jpg)

</details>

## Features

Nodes exchange data over wires. Some wires carry images or audio. Others carry numbers
in named channels.
For example, a [blob tracker](docs/tracking.md) takes a camera image and outputs the
positions of moving objects. If the first object is your hand, the channels `x1` and
`y1` give its position. [Bind](docs/concepts.md#bindings) a shape's horizontal and
vertical position to those channels and the shape will follow your hand.

- **Visuals.** Combine video, images and 3D models with
  [simulations](docs/simulations.md) of water, sand, smoke or [rigid bodies](examples/rigid-bodies/README.md).
  You can write [shaders in WGSL](docs/shaders.md) and use named
  [palettes and colormaps](docs/concepts.md#palettes).
- **Projection mapping.** [Scan a scene](#projection-onto-objects-and-walls) to align
  multiple projectors and place content on individual surfaces. You can also
  [map by hand](docs/mapping-without-camera.md) or use a
  [3D model](docs/mapping-without-camera.md#a-3d-model-of-the-object-model-mapping).
- **Live control.** Drive parameters from the [beat of a song](#beat-tracking), a MIDI
  controller, OSC messages, a [lighting desk](docs/dmx.md) or a
  [web page on your phone](docs/concepts.md#a-control-page-in-the-browser).
- **Shows.** Set a duration and transition for each scene or wait for a cue from a key,
  button or OSC message. [Show mode](docs/getting-started.md#show-mode) locks the project
  against edits. If the editor fails or the GPU device is lost, penumbra can restart at
  the current cue, up to three times in ten minutes.
- **Automation.** Every editor action is available as a command on a local
  [JSON control channel](docs/control.md). A script or Claude Code can build, edit and
  run a network and capture the result. `penumbra-cli mcp` exposes the same commands to
  MCP clients. We generated the gallery images headlessly with `python tools/gallery.py`.

The [node reference](docs/reference/nodes.md) lists over 200 built-in node types across
[eleven kinds of data](docs/concepts.md#nodes-families-and-data-kinds). You can also
write [Python scripts](docs/scripts.md), package a network as a reusable component or
choose from over 70 components in the [library](library/README.md).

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
each projector contributes where the images overlap. Camera measurements let you
[match colours across projectors](docs/helpers.md#blend-and-match). A flat-field correction evens out brightness across the wall.

The [scanning guide](docs/scanning.md) describes the process from setup to projection.
The [projection mapping skill](.claude/skills/projection-mapping/SKILL.md) gives Claude Code
step-by-step instructions for the same process.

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

If your network starts to look messy, move the mouse pointer over the node editor and
press `L`. penumbra automatically arranges the nodes in columns so you can follow the
flow of data from one column to the next.

Within each column, penumbra orders the nodes to minimise wire crossings. It routes wires
around nodes and keeps them apart. If you select two or more nodes, only those nodes move.
Press `Ctrl+Z` to undo the layout.

![The curl-noise example before and after arranging](assets/arrange.png)

## Inputs and outputs

You can [record video with sound](docs/recording.md), export tables and meshes, and
send live output to projectors or other applications. See the table for supported file
formats, devices and protocols.

<details>
<summary>Supported inputs and outputs</summary>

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
| Web addresses | Yes | | `table.web` turns JSON, CSV or text into a table and asks again at an interval. |
| TCP, UDP, serial ports | Yes | Yes | `chan.data_in` reads numbers and text. `out.data` sends channels and table rows as lines, JSON or bytes. |
| Pro DJ Link | Yes | | Reads tempo, beat and bar from Pioneer and AlphaTheta players and mixers. |
| Depth cameras | No | No | Kinect, RealSense and ZED are unsupported. |

</details>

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

## Documentation

Start with [Getting started](docs/getting-started.md) and the [glossary](docs/glossary.md).
The [documentation](docs/README.md) includes a reference for every
[node](docs/reference/nodes.md) and [command](docs/reference/commands.md).
You can also read the full manual on [one page](docs/penumbra.html). Click `?` on a node
to open the manual at that node's entry.

## Compared with TouchDesigner

penumbra is an alternative to TouchDesigner for live visuals. It can't open `.toe` or
`.tox` files and doesn't support the TouchDesigner Python API. To find a familiar operator,
type its TouchDesigner name in the add dialog. For example, try `noise top`.

These node families are roughly equivalent. penumbra has fewer operators in each family.

| TouchDesigner | TOP | CHOP | DAT | SOP | MAT | COMP | POP |
|---|---|---|---|---|---|---|---|
| penumbra | `tex` | `chan` | `table` | `geo` | `mat` | `comp` | `pts` |

**Porting a project.** With the [porting skill](.claude/skills/port-from-touchdesigner/SKILL.md),
Claude Code uses TouchDesigner's `toeexpand` to read a text version of the network. It
rebuilds the network in penumbra, translates GLSL shaders to WGSL and adapts the Python
code. You can give it a screenshot of the original to compare with the result. The projects
we've ported so far took 5 to 10 minutes each.

<details>
<summary>Current limitations and differences</summary>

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
- There are no built-in nodes for outgoing web requests or streaming via RTMP, SRT or WebRTC.
- Shaders use WGSL. There is no GLSL support or C++ plugin API.

</details>

## Scope

We focus on live installations and projection mapping. We want shows to run faster and
more reliably than in TouchDesigner. We limit new features to what a small team can maintain.
Support for hardware we don't own, such as depth cameras, depends on contributions from
people who can test it.

The developers use Claude Code to build penumbra. You can build a scene the same way by
describing it to Claude Code and letting it create the network. This workflow influenced
which nodes we included. For example, penumbra has relatively few logic nodes. For more
complex logic, we find it quicker to have Claude Code write a short Python script than
to wire up the equivalent network by hand.

**Compatibility.** Expect breaking changes before 1.0. Release notes list every rename.
The [project directory](docs/concepts.md#the-project-directory) stores the network in
plain text files (RON). You can inspect a diff, edit the files by hand or ask Claude Code
to update them. penumbra reloads the project when the files change on disk.

The project's founder used TouchDesigner for almost six years and has used penumbra
exclusively since version 0.2. The plan is to maintain penumbra for a long time.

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
| `cargo xtask stress engine TEST` | Run one test many times on two busy cores to find out whether it fails now and then. Takes about a minute, or add a number of runs. |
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

The people in `examples/silhouette-wake` and `examples/projection-people` come from Microsoft's
Rocketbox library, under the MIT license. Its text is beside the files in each folder.

## Disclaimer

penumbra is an independent project, not affiliated with, endorsed by or connected to
Derivative Inc. TouchDesigner is a trademark of Derivative Inc. Mentions of TouchDesigner in
this repository only describe where an idea came from or how penumbra differs. NDI® is a
registered trademark of Vizrt NDI AB.
