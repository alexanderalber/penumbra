# Getting started

## Running

On Windows, download the zip from the
[latest release](https://github.com/alexanderalber/penumbra/releases/latest), unpack it and
double-click `penumbra.exe`.

On a Mac with Apple silicon, download the file ending in `.dmg` from the same page, open it and
drag penumbra onto the Applications folder. When you open penumbra for the first time, macOS
blocks it because Apple has not notarized the app. Go to **System Settings > Privacy &
Security**, scroll down and click **Open Anyway**.

Or build it from source with a current stable Rust:

```
cargo run -p penumbra
```

On first launch, penumbra opens a demo. Click `/show` to see a reaction-diffusion
pattern grow around the title. Try changing `index` on `/palettes` to switch between
four colour schemes, or `text` on `/title` to change the word. To experiment with the
shader on `/sharpen`, edit `sharpen.wgsl` in the demo folder. The node reloads the file
when you save it.

**Keeping your changes.** The demo and the bundled examples reset every time you open
them, including when you restart penumbra. The status bar says `until reopened`.
To keep your edits, node positions and saved state, click the folder icon at the left
of the status bar and choose **Save copy as**. Pick a new or empty folder outside the
project and outside the folders of the demo and the examples. penumbra
copies the project files and the latest snapshot from `state/`, then opens the copy.

**Your own projects.** Each project has a folder containing `project.ron`. **New project** asks for a name and makes a folder with it. **Browse** changes where that folder goes. **Open project** opens an existing project.
The folder menu also lists recent projects, the demo and the examples. You can open
the current folder in your file manager. When you switch projects, penumbra saves the
current one and keeps the window and outputs open.

**When penumbra can't save.** A full disk or a write-protected folder stops the saving. The
top bar shows "autosave failed" with the reason. If you then open another project or close
the window, penumbra asks first. **Save copy as** puts the project with your changes into a
folder on another disk. **Open without saving** or **Close without saving** drops the changes
since the last save. **Cancel** keeps the project open, so you can free some space.

**When a copy can't be finished.** The other disk may be full too. The project then stays open.
penumbra deletes nothing: the files copied so far stay in the new folder, without a `project.ron`.
The message names the folder. Delete it yourself, or pick another one for the next try.

With no arguments, penumbra reopens your last project. If the project is missing or
can't be opened, penumbra opens the demo. On Windows the demo is in
`%LOCALAPPDATA%\penumbra\demo`. Elsewhere it is in `$XDG_DATA_HOME/penumbra/demo`
or `~/.local/share/penumbra/demo`.

**Version and licences.** Choose **About penumbra** at the bottom of the project menu
to see the version, Git commit, licences and trademarks. **Third-party notices** opens
the full licence texts in a browser. Press Escape to close the About window.

The [control channel](control.md) provides the same information and project operations
through `app.about`, `project.new`, `project.open`, `project.save_as`, `project.demo`,
`project.examples`, `project.example` and `project.recent`.

**Opening a project at launch.** Pass the project folder with `--project`. If it doesn't
contain a project, penumbra asks before creating one.

```
cargo run -p penumbra -- --project D:\shows\foyer
```

| Argument | Effect |
|---|---|
| `--project DIR` | Open the specified project folder. |
| `--port N` | Set the control channel port. The default is `PENUMBRA_PORT` if set, otherwise 9880. |
| `--fresh` | Start without loading the previous run's [persistent state](helpers.md#state) for feedback loops, caches and similar nodes. |
| `--headless SCRIPT` | [Run a script without a window](control.md#headless-runs). The script must call `project.save` to save changes unless you also pass `--save`. |

Only the [script node](scripts.md) requires Python 3.12 or newer. Install NumPy as well
if your scripts work with images or meshes.

## The window

![The window: the node editor on the left, parameters, viewer and change log on the right, the status bar at the bottom](../assets/screenshot.png)

- **Node editor (left).** Each node shows a live preview. Its header colour identifies
  its [family](concepts.md#nodes-families-and-data-kinds). Wire colours tell you what
  kind of data passes between nodes.
- **Parameters (top right).** Select a node to see its settings, name, type, description,
  lock, processing time and video memory use. Expand a section to see related settings.
  Less common settings are under `more`. Click `?` beside the type or in the node's
  header to open [its documentation](#the-documentation-page).
  With several nodes of one type selected, a change goes to all of them. `differs` marks a
  setting whose values are not the same; hover over it to see them.
- **[Viewer](#the-viewer) (middle right).** Inspect the selected node's output. Use the
  pin at the right of its title row to keep watching it while you edit another node, or the
  arrow beside it to open a separate window.
- **Changes (bottom right).** The newest edit comes first. Each entry identifies the source
  of the change, such as you, Claude or an edit to the project file. Hover over an entry
  to highlight the affected nodes. Click to select them. Use Undo and Redo in the header.
- **Status bar (bottom).** Open the project menu or pause and resume the show clock here.
  The bar shows the frame number, time, outputs, control port, GPU and whether changes
  have been saved to `project.ron`. Hover over the outputs for details.

**Reading previews.** Channel nodes display numbers and, if you enable "channel bars",
a bar for each value. For channels with many samples, such as a spectrum or `chan.trail`,
the preview shows a graph with the latest sample on the right and the first channel's
value at the top left. The graphs for `chan.trail` and `audio` nodes are as tall as
image previews.

**Checking performance.** Click the processing time in the status bar to see a graph of
recent frames and the CPU and GPU load. On NVIDIA GPUs you can also see power draw,
temperature, clock speed and what limits it. The video memory indicator turns yellow at
80% and red at 90%. Its popup shows the memory held by wgpu and the working set.

**Arranging the window.** Click a section header on the right to collapse or expand it.
Drag the column edge to resize it. The project stores the open sections and the column's
width as a fraction of the window.

penumbra remembers the window position, size and maximised state in
`%LOCALAPPDATA%\penumbra\window.json`. It opens maximised on first launch or if the
previous position is no longer on a connected display. Use `ui.window` to read or
change the window position.

## A first network

You'll make a noise pattern that gets brighter and darker once a second. Choose **New project** from the folder menu to start with an empty canvas. You only need one display.

1. **Create the image.** Move the pointer over the node editor and press Tab, or
   double-click the empty canvas. Type `noise` and choose `noise` on the `tex` tab.
   Select the new node to see its output in the viewer.
2. **Adjust the contrast.** With only the noise node selected, press Tab and add
   `tex` > `level`. penumbra places the new node to the right and connects the two.
   Select the level node. Drag `contrast` or type a value beside the slider and watch
   the image change. A single drag counts as one undo step. Click the reset button
   to restore the default. The circled "i" explains each setting.
3. **Generate a changing value.** Add `chan` > `lfo`. This low-frequency oscillator
   produces a number that rises and falls. The default `rate` is 1 Hz, or one cycle
   per second. Set both `amplitude` and `offset` to 0.5 so the value varies between
   0 and 1.
4. **Control the brightness.** Select the level node so you can see its parameters.
   Drag a wire from the oscillator's output on its right edge to the `brightness` row.
   The row now shows the changing value and the image pulses in the viewer. This
   connection is called a [binding](concepts.md#bindings).
5. **Display the result.** Select only the level node and add `out` > `projector`.
   Check that a wire connects the level output to the projector input. For a separate
   desktop window, turn on `window`. For full screen, choose a `display` from the
   [list of outputs](helpers.md#outputs). Turn on `active` to see the result.

penumbra saves your work automatically about a second after each edit. You can also
send `project.save` over the control channel to save immediately.

**Changing a connection.** Drag from an output on the right edge of a node to an input
on the left edge of another. To disconnect a wire, drag its input end onto empty canvas.

**Projector options.** The projector window keeps running smoothly when you minimise
the editor. The viewer's separate window can slow down. The projector window reopens
at its last position (`window_place`). Turn on `borderless` to hide the title bar.
Turning off `active` closes the output and stops processing nodes used only by that
output. To [map the image onto a surface](mapping-without-camera.md), insert a
`tex.mapper` before the projector and drag the corners and mesh in the viewer.

**Finding more nodes.** Search works across tabs. As you type, unmatched entries turn
grey. Tab cycles through tabs with matches. Press Enter to choose an exact match or,
if there is none, the first match. You can also click an entry or search by a
TouchDesigner name such as `noise top`.

Each node type appears on one tab. Common types come first. Live inputs such as
cameras, NDI, OSC and keyboard input appear under "inputs". Most tabs correspond to
node families. A few group nodes by task.

- `rendering` contains the 3D nodes. `system` contains scripts, components and notes.
- `mapping` includes `tex.mapper`, `tex.surface_mapper`, `tex.scan` and shapes. Projector outputs are under `out`.
- `simulations` includes `tex.fluid`, `vol.smoke` and rigid bodies.
- `library` contains ready-made effects.

## The documentation page

Click `?` in a node header or beside the node type in the parameter panel. Your browser
opens the node's entry in `docs/penumbra.html`, the offline manual that comes with every release.

The page includes all the guides, node types and commands. Expand an entry to see its
details and links to the guides that mention it.

The search box lists the places that contain all your search terms, names first. Click a
result to jump there, or press Enter for the first one. The browser's Back button returns to
the results. Escape clears the search.

Use `help.open {kind}` to open a node, command or guide such as `scanning` from the
control channel. It returns the file path and URL. With `open: false` or in a headless
run, it leaves the browser closed. To link directly to an entry, append its name after
`#`, for example `penumbra.html#tex.shapes`.

## Moving around

| Action in the node editor | Result |
|---|---|
| left-drag a node | move it (with the rest of the selection) |
| click a node | select it; Shift or Ctrl toggles it in the selection |
| left-drag on empty canvas | select by box; Shift or Ctrl adds to the selection |
| right- or middle-drag | pan |
| mouse wheel | zoom around the pointer |
| right-click a node | its menu: view (pin), pause thumbnail, lock, replace (another kind under the same name, keeping the params, wires and bindings that fit), delete, delete and disconnect, cut, copy, group |
| right-click a wire | delete the connection; on a binding line, remove the binding |
| point at a port | its name, data kind and what it holds |
| right-click empty canvas | the editor's options: arrange, channel bars, the viewer as background, all binding lines, Helpers, Show mode, thumbnails and their rate |
| double-click a note | write in it; Escape or a click outside ends writing |
| Tab, double-click on canvas | add a node |
| Delete or Backspace | delete the selection. When exactly one input of a deleted node is wired, the nodes that read it read its source instead |
| Shift+Delete | delete the selection and leave the inputs that read it empty |
| F | zoom to fit all nodes |
| L | arrange nodes automatically. Select two or more to arrange just those nodes |
| R | reset the selected nodes (feedback loops, caches, time machines, trackers start over), or every stateful node of this level when nothing is selected |
| Ctrl+A | select all |
| Ctrl+C, Ctrl+X, Ctrl+V | copy, cut, paste (nodes are stored as text on the system clipboard) |
| Ctrl+G | group the selection into a component |
| I, double-click a component | go into the component |
| U | up one level |
| Ctrl+Z, Ctrl+Shift+Z or Ctrl+Y | undo, redo |
| Space | play or pause. A project with a `chan.keyboard_in` that lists `space` keeps the key for itself |

Most shortcuts apply to the pane under the pointer. To fit the entire network on screen,
move the pointer over the node editor and press F. If the layout is hard to follow, press L
to arrange the nodes in columns.

Dragging nodes counts as a single edit. Undo and redo normally apply to the whole project.
While typing, you undo text edits. Over the region editor's image, you undo changes to
the region grouping, which is stored in a separate file beside the scan.

## The viewer

The viewer shows the selected node's output. If a node has several outputs, choose one in
the dropdown in the title row. The icons at the right of that row are:

- **pin**: keeps that node in view while you edit others.
- **window** (an arrow leaving a frame): also shows the node in a separate window, for example
  on a second monitor.

Every icon in the viewer has a tooltip that says what it does and names its key if it has one.

**Editing in the viewer.** For nodes you can edit in the picture, such as `tex.mapper`,
`tex.surface_mapper` and `tex.shapes`, the controls have fixed places:

- **Left of the picture:** the tools and the alignment grid.
- **Under the picture:** coordinates or a hint, the zoom, and an icon that fits the picture.
- **The block below:** the selected corner, point or shape. A dropdown lists all of them, the
  icons act on the selected one and the fields hold its values.

A right click in the picture opens a menu with the same actions. Dragging with the right
button moves the picture.

**Size.** The default aspect ratio is 16:9. Drag the top edge to change it or double-click
the edge to restore 16:9. The project stores this setting (`ui.options {viewer_aspect}`).
If there isn't enough vertical space, the viewer shrinks to leave room for the parameters.

**Reading channel plots.** The vertical axis shows the value. The horizontal axis usually
shows how many seconds ago each sample was recorded. For a channel with one value per
frame, the viewer plots the last 240 frames. For a channel with multiple samples, it plots
all of them. A `chan.trail` plot spans the full `length` and fills from the right.
Spectra and image rows use sample numbers along the horizontal axis.

**Comparing channels.** A tempo of 120 BPM and a level between 0 and 1 are hard to read
on the same scale. Click the scale icon in the title row (an `A` in automatic mode) to
give each channel its own plot and scale, or to switch back to a shared scale. In
automatic mode the viewer separates the plots when a changing signal would look flat.
The project remembers your choice (`ui.options {chan_scale}`).

**Audio.** For `chan.beat_analysis`, the viewer initially shows
[meters](audio.md#the-meters-in-the-viewer). Click the icon with the level bars in the
title row to switch between meters and plots. The project stores this choice too
(`ui.options {audio_view}`).

**Interactive previews.** You can [look around a 3D scene](navigation.md), adjust a
mapper's corners and mesh or edit shapes in `tex.shapes`. To [group scanned faces into
regions](scanning.md#51-regions-scanregions), open `regions_camera.png` with `tex.image_file`.

## When a frame takes too long

At 60 Hz each frame has about 16.7 ms to finish. If it takes longer, the display may
repeat the previous frame. Check the time in the status bar.

To measure a slow part of a show, call `cook.profile` with `{"reset": true}`, play that
part, then call `cook.profile` again. The results cover the interval since the reset
and report milliseconds per frame.

- `frame_ms` splits the frame into its steps: the cook pass, handing pictures to the editor
  (`publish`), drawing free views, and so on.
- `pass_ms` splits the cook pass. `nodes_cook` is the nodes' own work. `walking` and the gap
  between `nodes_visit` and `nodes_cook` are what the scheduler spends.
- `groups` sums the nodes by component, `kinds` by node kind, `nodes` lists them one by one.
  `under` narrows all three to one component: `{"under": "/stage"}` sums by its children.

**CPU time.** A node's `cook_ms` measures work on the CPU. For a `tex` node this includes
recording commands and submitting them to the GPU.

**GPU time.** The first call to `cook.profile` starts GPU timing for one minute. If timing
was off, `gpu_ms` is initially null. Call again a few frames later to read the time spent
on each node's render passes, compute operations and copies. Each call extends timing by
another minute. Pass `{"gpu": false}` to stop immediately.

In the `gpu` block, `nodes_ms` adds up the times for all nodes. `span_ms` measures the
interval from the first timed operation to the last, including gaps. Neither metric times
thumbnails, outputs, the editor or video input and output directly. On GPUs without
timestamp queries, `gpu.state` reads `unsupported` and `gpu_ms` stays null.

**Using the status bar.** Click the cook time to plot the last few seconds. Opening
the popup enables GPU timing. A green line shows GPU time per frame and the list below
identifies the three most expensive nodes. The status bar shows `gpu` beside `cook`
while timing is active. The popup says `unsupported` if timestamp queries are unavailable.

If GPU time accounts for most of the frame and CPU cook time is short, try lowering the
resolution or simplifying the shader. `cook.meter` reports the same measurements.
Pass `{"time_gpu": 10}` to keep timing active for 10 seconds.

## When the GPU gives up

**Low video memory.** At 90% of the video memory budget Windows assigns to penumbra,
new texture allocations fail. Other programs can reduce this budget by using video memory.
Check `VRAM` in the status bar to see how much of the current budget is in use.

A node that requests too much memory reports an error. `tex.time_machine` can store fewer
frames and issue a warning. Hover over a node to see its memory use below its cook time.
`node.memory` lists nodes by memory use and compares their total with penumbra's allocations.

**Device loss.** A driver reset or another program exhausting video memory can cause
penumbra to lose access to the GPU. Outside show mode, penumbra saves the project file,
skips saving node state, displays a message and exits with code 3.

On the next launch, the show clock is paused. The status bar explains what happened.
Fix the cause, then press Play. The error record remains in
`%LOCALAPPDATA%\penumbra\gpu-lost.json` until the next launch reads it.
In [show mode](#show-mode), penumbra tries to restart automatically.

## Show mode

Show mode protects a project from accidental edits during a performance. To turn it on,
right-click an empty area of the canvas and choose **Show mode**, press Ctrl+Shift+L
or run `penumbra-cli ctl show.lock`. To exit, click **Unlock** twice or send `show.unlock`.

**What you can still control.** OSC, DMX, keys, mouse, audio and cameras continue to work.
The Play/Pause button is disabled, but a script or cue program can still pause and resume
the clock with `cook.play`.

**Show screen.** The show screen replaces the network. Skipping thumbnails and the viewer
reduces processing time. Enable `show` on any `chan.button`, `chan.slider` or `chan.dropdown`
you want to use during the performance. The controls appear below Unlock in the order of
their positions in the network, top to bottom and then left to right. Buttons with a
`label` display it on the button. Other controls display the label or node name above them.
Every `out.video` and `out.audio_file` has a **record** button below the controls, unless a
channel drives its `record`.

Use these controls as you would on the node. You can also send `chan.press`, `chan.pick`
or `node.set` on `value`. `show.status` lists the controls and their values. Changes
don't create undo steps. When you unlock the project, penumbra keeps and saves the values.

**What the lock prevents.** Both the editor and control channel reject edits, node moves,
undo, redo, saves, project switches, scans, palette and component edits and OSC learn.
The error message tells you how to unlock the project. During the show, penumbra still
saves node state in `state/` but leaves `project.ron` and `layout.ron` unchanged. If you
edit `project.ron` on disk, penumbra loads the changes at the next file check after unlocking.

**If the operator's monitor goes away.** Windows can move the editor onto a projector. In show
mode the projector keeps its picture, in front of the editor. penumbra moves the editor to a
display that shows no output. Without such a display it minimises the editor, and brings it
back about two seconds after the monitor returns. The editor only makes way for a projector that
shows a picture. If the output window can't open, or its picture is gone for ten seconds, the
minimised editor comes back so that you can see the error. To get to the editor before that, press
Alt+Tab. It then stays in front of that projector until you minimise it or the connected
displays change. If the editor was on a projector's display when you turned show mode on,
that projector stays closed.

**The console window.** On Windows, closing the console window that penumbra was started with
quits penumbra, also in show mode. Minimise it instead. Ctrl+C or Ctrl+Break in that window
quits it too, and recordings finish first. In show mode the first Ctrl+C only writes a line to
the console, so copying text there does not end the show. Press Ctrl+C again after one second
and within ten to end it. One more Ctrl+C while penumbra closes ends it at once and can leave a
recording unplayable. On Linux and macOS, and in a `--headless` run, Ctrl+C ends penumbra at once.

**Crash recovery.** If the GPU device is lost or the editor fails (exit code 3), penumbra
restarts immediately without prompting. The clock advances as if the show had continued.
It opens the project the show was running and restores its node state, whatever
`--project` or `--fresh` said at the first launch.
After three restarts in ten minutes, penumbra stops trying. Use `show.status` to check
whether show mode is active and how many restarts remain.

If you start penumbra yourself after a crash, for example after the third restart, the project
opens with the clock paused, also in show mode. Animations, videos and cues stand still, and Play
is disabled. Fix the cause of the crash first. Then run `penumbra-cli ctl cook.play` to start the
clock and stay in show mode. You can also click **Unlock** twice, press Play and turn show mode on
again.

If the editor window doesn't open because the GPU isn't ready, penumbra keeps trying. It
waits 2 seconds before the second start and doubles the wait each time, up to a minute.
These attempts don't count toward the three restarts. A message shows the wait. Click **OK**
there or send `show.unlock` to stop.

- Switches and sliders retain their values. Parameters set by address over OSC or HTTP
  also retain their values, even if the controller sends no further messages.
- `chan.sequence` resumes at the current cue. `audio.file` and
  `tex.video_file` resume within a second of their previous position, and a video stays in
  step with its sound. A cue list linked to the music (`beats.cues`) follows the
  corresponding section of the track.

If `project.ron` is damaged, missing or held by another program (a backup, a virus scanner)
when penumbra starts, the show stays empty. penumbra keeps trying to read the file, also in
show mode. The project appears with its kept values as soon as the file loads. Until then,
the editor and `file_error` in `show.status` say what is wrong. penumbra leaves the file and
the node state in `state/` as they are.

**Between runs.** To preserve a particular version for a performance, copy the project
folder or tag it in version control before enabling show mode. Show mode persists across
restarts in `%LOCALAPPDATA%\penumbra\show-mode.json`. The adjacent `show-values.json`
stores control values, parameters set by address and cue positions until you unlock.

penumbra restores these values even after a normal shutdown. It ignores them if the
project changed or someone edited `project.ron`. It also skips values that no longer
fit their parameters and parameters that are now bound or locked.
