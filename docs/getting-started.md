# Getting started

## Running

On Windows, download the zip from the
[latest release](https://github.com/alexanderalber/penumbra/releases/latest), unpack it and
double-click `penumbra.exe`. Or build it from source with a current stable Rust:

```
cargo run -p penumbra
```

With no arguments the app opens the project that was open last. The first time (or when that
project is gone or does not open) it opens a demo project, made in
`%LOCALAPPDATA%\penumbra\demo` on Windows (`$XDG_DATA_HOME/penumbra/demo` or
`~/.local/share/penumbra/demo` elsewhere); the project menu brings it back any time.
It grows reaction-diffusion patterns around the title: click `/show` to see them in the
viewer. `/sharpen` runs the shader `sharpen.wgsl` in the demo's folder; edit and save it and
the node reloads. `/palettes` `index` picks one of four colourings, `/title` `text` the word
the pattern keeps clear of.

A project is a directory with a `project.ron`. The folder button at the left end of the status
bar opens the project menu: **New project** (pick or make an empty folder), **Open project**,
**Save copy as** (copy the project into a new or empty folder and go on there), the recently
opened projects, the demo, the examples that come with penumbra, and the project's folder in the
file manager. The project that was open is written first; the window and the outputs stay. The
same from the [control channel](control.md): `project.new`, `project.open`, `project.save_as`,
`project.demo`, `project.examples`, `project.example`, `project.recent`. **About penumbra** at
the end of the menu shows the version, the commit it was built from, penumbra's licence, the
licences of the crates it is built from and the trademarks. **Third-party notices** there opens
the full licence texts in the browser. Escape closes the window; `app.about` answers the same.

The demo and the examples start fresh on every open, also when the app starts with one of them
as the last project: changes, saved node state and node positions from before are gone. Within
a run they are saved as usual. The status bar says `until reopened` while one of them is open;
**Save copy as** makes a project of your own that keeps them. A copy takes every file of the
project folder along and, of the `state/` folder, the latest snapshot.

A project can also be given at the start. If the folder has no project yet, the app asks before
it makes one:

```
cargo run -p penumbra -- --project D:\shows\foyer
```

Other arguments:

| argument | |
|---|---|
| `--project DIR` | the project directory (default: the project open last, else the demo) |
| `--port N` | the control channel's port (default `PENUMBRA_PORT`, else 9880) |
| `--fresh` | start without what feedback loops, caches and similar nodes kept from the last run (see [persistent state](helpers.md#state)) |
| `--headless SCRIPT` | run without a window, driven by a script (see [Control](control.md#headless-runs)). It saves the project only where the script calls `project.save`, or always with `--save` |

The script node needs a Python 3.12 or newer installed, and numpy for pictures and meshes (see
[Scripts](scripts.md)); everything else runs without them.

## The window

![The window: the node editor on the left, parameters, viewer and change log on the right, the status bar at the bottom](../assets/screenshot.png)

- **The node editor** (left) shows the network: nodes with live thumbnails, wired output to
  input. The colour of a node's header is its family, the colour of a wire the kind of data it
  carries (see [Concepts](concepts.md)). A channel node shows its values (with a bar, when the
  editor's "channel bars" are on); one whose channels hold many samples (`chan.trail`,
  a spectrum) shows them as a small plot instead, the newest at the right and
  the first channel's value at the top left. `chan.trail` and the sound nodes (`audio`) get a taller body
  for it, as tall as a picture's.
- **Parameters** (top right): the selected node's name, kind, a one-line summary, the lock, its
  cook time and the video memory it holds, and its params. Params that belong together sit in folded sections, the rarely
  used ones under "more". The `?` beside the kind opens the node's documentation in the
  browser, as the `?` at the right end of every node's header in the editor does (see
  [the documentation page](#the-documentation-page)).
- **Viewer** (middle right): the selected node's output, or the node pinned with `pin`;
  `window` shows it in a window of its own. Channels are drawn as curves, geometry and renders
  can be looked around in, and some nodes are edited right here (a mapper's corners, shapes,
  a scan's regions). Details in [The viewer](#the-viewer).
- **Changes** (bottom right): every edit, newest first, with who made it (you, Claude, the
  project file). Hover an entry to outline the nodes it touched, click it to select them.
  Undo and Redo sit in its header.
- **The status bar**: the project menu (the folder, with **About penumbra** at its end), play and
  pause of the show clock (locked in show mode), the frame and the time, how long the last cook pass took (click it for the last seconds as a
  plot, the CPU and GPU load and, on NVIDIA GPUs, power draw, temperature, clock and what
  holds the clock back), the share of video memory in use (yellow from 80 %, red from 90 %;
  the popup shows it as a bar with what wgpu holds and the working set), the outputs (hover
  for details), the control channel's port, the GPU,
  and whether `project.ron` is written yet.

Each section of the right column folds by its header; the open state is kept with the project.
The column keeps its share of the window's width when the window is resized; drag its edge to
change the share (also kept with the project).

The window opens where it was last time, with its size, maximised or not (kept in
`%LOCALAPPDATA%\penumbra\window.json`), so a setup that shares the screen with other windows,
a terminal beside it, say, stays arranged across restarts. The first time, or when that spot is
no longer on any display (one was unplugged), it opens maximised. `ui.window` reads and moves
it.

## A first network

1. **Add a node:** press Tab, or double-click on empty canvas. The add dialog has a tab per
   family; small families share one: `rendering` holds the 3D ones, `system` the scripts,
   components and notes. Two tabs hold a topic instead of a family. `mapping` has what setting
   up projectors needs: `tex.mapper`, the scan and its shapes (`out.projector` itself is
   under `out`). `simulations` has `tex.fluid`, the smoke of `vol.smoke` and the rigid bodies of
   `physics`. Each type is in one
   tab only, so `tex.scan` is under `mapping`, not `tex`. Tab cycles the tabs; while you type, it
   skips tabs without a match, so the search finds a type from any tab.
   Typing greys out the types that do not match, Enter takes the type named exactly as typed,
   else the first match; a click takes any. A TouchDesigner name works with its family word:
   `noise top` opens `tex` on `noise`. Try `tex` > `noise`. The everyday types come first in each tab. Live inputs
   (cameras, NDI, OSC, the keyboard and the like) stand apart under "inputs". Ready-made effects
   are in the `library` tab.
2. **Add a second one fed from the first:** with exactly one node selected, a new node is
   wired to it and placed to its right. Select the noise, add `tex` > `level`.
3. **Wire by hand:** drag from an output (right edge of a node) to an input (left edge). Drag
   a connected input away to pick its wire up; drop it on nothing to disconnect.
4. **Change params:** select the level node and drag `contrast`, or type a number into the
   field beside the slider. One drag is one undo step. A param away from its default gets a
   reset button. The circled "i" before a param's name explains it.
5. **Make it move:** add `chan` > `lfo`, then drag a wire from its output onto the level's
   `brightness` row. The param is now bound: it follows the channel and shows the live value
   (see [bindings](concepts.md#bindings)).
6. **Show it on a projector:** add `system` > `projector`, wire the level into it and pick a
   `display` (the [Helpers window](helpers.md#outputs) lists them). With `active` on, a
   fullscreen window opens on that display. Without a second display, turn `window` on: the
   picture opens in a window of its own beside the editor. It keeps running smoothly while the
   editor is minimised, which the viewer's window does not. The window opens again where you
   last moved it (param `window_place`); `borderless` drops its title bar. With `active` off, the window closes and the chain that only this projector shows stops cooking. For projection mapping, put a `tex.mapper`
   between the content and the projector: its corners and mesh are dragged in the viewer (see
   [Mapping without a camera](mapping-without-camera.md)).

Everything is written to the project directory a second after each change; there is no save
command. Close the app (or open another project) and come back to it, and the network is back.

## The documentation page

`docs/penumbra.html` (in the release zip beside `penumbra.exe`) holds all of this documentation
in one page for the browser, offline: these guides, every node kind with its inputs, outputs and
params, and every command, each folded until opened. The filter box at the top narrows the
entries to those holding all the words typed (Enter jumps to the first, Escape clears); an entry
lists the places in the guides that mention it.

Click the `?` in a node's header, or the one beside the kind in the parameters, and the page
opens in the default browser at that node's entry. `help.open {kind}` does the same from the
control channel (`kind` may also be a command or a guide such as `scanning`) and answers with
the page's file and URL; with `open: false`, and in headless runs, it opens nothing. A link to
an entry is the page's address with `#` and the kind or command: `penumbra.html#tex.shapes`.

## Moving around

| | |
|---|---|
| left-drag a node | move it (with the rest of the selection) |
| click a node | select it; Shift or Ctrl toggles it in the selection |
| left-drag on empty canvas | select by box; Shift or Ctrl adds to the selection |
| right- or middle-drag | pan |
| mouse wheel | zoom around the pointer |
| right-click a node | its menu: view (pin), pause thumbnail, lock, replace (another kind under the same name, keeping the params, wires and bindings that fit), delete, cut, copy, group |
| right-click a wire | delete the connection; on a binding line, remove the binding |
| point at a port | its name, data kind and what it holds |
| right-click empty canvas | the editor's options: arrange, channel bars, the viewer as background, all binding lines, Helpers, Show mode, thumbnails and their rate |
| double-click a note | write in it; Escape or a click outside ends writing |
| Tab, double-click on canvas | add a node |
| Delete or Backspace | delete the selection |
| F | frame all nodes |
| L | arrange the nodes (the selection when two or more are selected) |
| R | reset the selected nodes (feedback loops, caches, time machines, trackers start over), or every stateful node of this level when nothing is selected |
| Ctrl+A | select all |
| Ctrl+C, Ctrl+X, Ctrl+V | copy, cut, paste (the nodes travel as text on the system clipboard) |
| Ctrl+G | group the selection into a component |
| I, double-click a component | go into the component |
| U | up one level |
| Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y | undo, redo |

Keys go to the pane under the pointer, so F over the viewer does not frame the editor. Undo and
redo work everywhere except while a text field has the focus, and over the region editor's
picture, where they step through its own changes (the grouping is a file next to the scan, not
part of the project). Moving nodes is an edit too: a
drag is one step in the same history.

## The viewer

The viewer shows the selected node's output, or the node pinned with `pin`. `window` shows it
in a window of its own (on a second monitor, say). Its picture area stays
16:9 as the column grows and shrinks; drag its top edge for another shape, which is kept with
the project, and double-click the edge to go back to 16:9 (`ui.options {viewer_aspect}`).
When the window is too low, the viewer gets shorter so the parameters keep some room. A
node with several outputs gets a button per output. For geometry and renders it can also look
around in the scene ([Looking around in 3D](navigation.md)).

Channels are drawn as curves with a value axis
and, along the bottom, seconds before now (the last 240 frames of a channel with one value,
all samples of one with many; a spectrum or a picture's row is counted by sample instead). A
`chan.trail` that is still filling spans its full `length` and grows in from the right. The
`scale` button switches between one shared scale for all channels, a lane per channel with
its own scale, and auto, which takes lanes when a channel that moves would be flat on the
shared scale (`bpm` next to levels of 0 to 1). The choice is kept with the project
(`ui.options {chan_scale}`). A `chan.beat_analysis` shows its meters instead (see
[Audio](audio.md#the-meters-in-the-viewer)); `view: meters` in the header switches to the
plot and back, kept with the project as well (`ui.options {audio_view}`).

Some nodes are edited right in the viewer: a mapper's corners and mesh, a `tex.shapes`' shapes,
and a `tex.image_file` showing a scanned scene's `regions_camera.png`, whose faces are grouped
into regions there ([Scanning](scanning.md#51-regions-scanregions)).

## When a frame takes too long

The status bar shows how long a frame takes. Above 16.7 ms a 60 Hz output shows frames twice.
`cook.profile` tells where that time goes, in milliseconds per frame:

- `frame_ms` splits the frame into its steps: the cook pass, handing pictures to the editor
  (`publish`), drawing free views, and so on.
- `pass_ms` splits the cook pass. `nodes_cook` is the nodes' own work. `walking` and the gap
  between `nodes_visit` and `nodes_cook` are what the scheduler spends.
- `groups` sums the nodes by component, `kinds` by node kind, `nodes` lists them one by one.
  `under` narrows all three to one component: `{"under": "/stage"}` sums by its children.

The numbers add up from the last `{"reset": true}`. So reset, let the show play the part that
is slow, then read. A node's `cook_ms` is CPU time: for a `tex` node, recording and handing
its work to the GPU.

**GPU time.** `gpu_ms` beside `cook_ms` is the time the GPU spends running the node's work:
its render passes, compute steps and copies. The GPU is timed for one minute after each
`cook.profile` call. The first call after a pause therefore has `gpu_ms` null; read again a
few frames later. `{"gpu": false}` stops the timing at once. The `gpu` block sums up:
`nodes_ms` is all nodes together, `span_ms` the GPU's time from the first timed work of a frame
to the last, gaps included. GPU work outside the nodes is in neither: thumbnails, outputs, the
editor, video in and out. On a GPU without timestamp queries (Apple GPUs) `gpu.state` says
`unsupported` and `gpu_ms` stays null.

**GPU time in the status bar.** A click on the cook time opens the last seconds as a plot. While
this popup is open, the GPU is timed too. The plot gets a green line for the GPU time per frame,
and the numbers below name the three nodes that take most of it. The status bar shows `gpu` beside
`cook` as long as the timing runs. A GPU time near the frame time with a small cook time means
the GPU is the limit: a lighter shader or a lower resolution helps there. `cook.meter` gives the
same numbers; `{"time_gpu": 10}` keeps the timing on for 10 seconds. On a GPU without timestamp
queries the popup says `unsupported`.

## When the GPU gives up

penumbra stops creating GPU memory at 90 % of what Windows grants it, so a node asking for too
much gets an error (or, for `tex.time_machine`, fewer frames and a warning) instead of taking
the driver down. The status bar's `VRAM` share counts against that grant: at 90 %
new textures fail. The grant shrinks while other programs hold video memory. To find what holds
it, hover a node: below its cook time it shows its video memory. `node.memory` lists the nodes
by size, with their total against what penumbra has allocated. Should the GPU device still be lost (a driver reset, another program filling
the GPU), penumbra saves the project file but no state, shows a message and exits with code 3.
The next start opens the project with the show clock stopped and says why in the status bar;
press play once the cause is fixed. The record of that lives in
`%LOCALAPPDATA%\penumbra\gpu-lost.json` until the next start reads it.
In show mode the app starts again by itself instead, see below.

## Show mode

Show mode keeps penumbra from touching a project during a performance. Switch it on with
**Show mode** in the editor's menu (right-click on empty canvas), with Ctrl+Shift+L,
or with `show.lock` over the control channel (`penumbra-cli ctl show.lock`). `show.unlock`, or
**Unlock** clicked twice, ends it.

While show mode is on:

- **Locked:** edits, node moves, undo and redo are refused, from the editor and the control
  channel alike, with a message that names `show.unlock`. So are saving, switching projects,
  scans, palettes, components and OSC learn.
- **Nothing written:** `project.ron` and the editor's `layout.ron` stay as they are, and an
  edit of `project.ron` on disk is not loaded. After `show.unlock` the next look at the file
  loads it. Node state (the `state` folder) is still saved.
- **Live:** OSC and DMX values, the control channel's other commands, keys, mouse, audio and
  cameras keep driving the show.
- **The clock:** the Play/Pause button in the status bar is locked, so a click by mistake
  cannot stop the show. `cook.play` over the control channel still pauses and runs the clock,
  for a script or cue software that does it on purpose.
- **The editor:** shows a plain screen instead of the network. Without thumbnails and viewer
  the cook pass gets shorter.
- **Controls on the show screen:** every `chan.button`, `chan.slider` and `chan.dropdown` with
  `show` ticked appears below Unlock, top to bottom, then left to right as the nodes sit in the
  network. A slider, a dropdown and a button without a `label` have their name above them
  (`label` or node name); a button with a `label` shows it on its face. Pressing, switching,
  dragging and picking work there as on the node. `chan.press`, `chan.pick` and `node.set` on
  their `value` work too. These changes make no
  undo step and are not written into `project.ron` during the show. After `show.unlock` they
  stay and are saved at once. `show.status` lists the controls with their values.
- **After a crash:** when the GPU device is lost or the editor fails (exit code 3), penumbra
  starts again at once, without a message, and the clock runs on where it would be. The show
  screen's switches and sliders keep the values they had. So do params a desk or a page set
  by address over OSC or HTTP, even when the desk sends nothing new. A `chan.sequence` goes on
  at the cue that was playing. An `audio.file` plays on from where it was, to the second, so a
  cue list that follows the music (`beats.cues`) stands at the music's section. After 3 restarts within 10 minutes it stops trying and ends as
  usual.

A copied or tagged project folder plus show mode is then the frozen state for a performance.
Show mode survives a restart; it is kept in `%LOCALAPPDATA%\penumbra\show-mode.json`. The
show screen's values, the params set by address and the cue lists' places wait beside it in
`show-values.json` until show mode ends. They are set again at the next start in show mode,
also after closing the app. Values for another project, or for a `project.ron` edited
meanwhile, are ignored. So is a value that no longer fits its param, or a param that is bound
or locked now.
`show.status` says whether it is on and how many restarts are left.
