# Control

Use the local control channel to build and edit networks, run tests or capture images
from another program. Every action available in the editor has a corresponding command.
See the [command reference](reference/commands.md) or send `commands` to the running app
to get the full list.

To control a show from a lighting desk, QLab or a phone, see [OSC](helpers.md#osc)
and `chan.osc_in`. For browser controls, see
[A control page in the browser](concepts.md#a-control-page-in-the-browser) and `chan.http_in`.

## `penumbra-cli ctl`

Start penumbra first. Each invocation of `penumbra-cli ctl` sends one request and prints
the reply. These commands list the nodes, add a noise texture, change its speed and
save a snapshot.

```
cargo run -p penumbra-cli -- ctl node.list
penumbra-cli ctl node.create path=/noise1 kind=tex.noise
penumbra-cli ctl node.set '{"path": "/noise1", "params": {"speed": 0.5}}'
penumbra-cli ctl node.snapshot path=/noise1 file=noise.png
```

Supply parameters as a single JSON object or as `key=value` pairs. The CLI parses each
value as JSON if possible and otherwise treats it as a string. The exit code is 0
when the reply contains `"ok": true`. Put `--port N` before `ctl` to use a different port.

Run `penumbra-cli` with no arguments to check whether the app responds.
Use `penumbra-cli soak` to run the engine without a window and check for leaks and
stalls. Run `penumbra-cli soak --help` for details.

## MCP server

Claude Code, Claude Desktop and other [Model Context Protocol](https://modelcontextprotocol.io)
clients can send commands and receive images directly through `penumbra-cli mcp`.
The server communicates with the client over stdin and stdout. Like `ctl`, it connects
to the running app on port 9880 by default. Change the port with `--port N` before `mcp`
or set `PENUMBRA_PORT`.

For Claude Code, use the first command if `penumbra-cli` is on your path. The second
example specifies the executable and connects to port 9881.

```
claude mcp add penumbra -- penumbra-cli mcp
claude mcp add penumbra -- C:\penumbra\penumbra-cli.exe --port 9881 mcp
```

On Windows, a running MCP server locks its executable. Each Claude Code session starts a
server, so using the build output directly can prevent the next build from replacing it.
If you build from source, run `cargo xtask mcp` and point the client at the copy in
`target/mcp/`. This command builds `penumbra-cli` in release mode and updates the copy.
Run it again after changing `penumbra-cli`. Existing sessions keep using the old server
until they reconnect (`/mcp` in Claude Code).

| Tool | |
|---|---|
| `command_list` | every command with its summary; `filter` |
| `command_run` | one command: `{id, params?}` |
| `command_batch` | several commands in order: `{steps: [{id, params?}], stop_on_error?, label?}`, as one change log entry named `label` (see [Taking turns](#taking-turns)); steps before a failure stay applied |
| `doc_inspect` | the project (`project.info`) and every node (`node.list`) |
| `render_preview` | a node's picture as PNG (`node.snapshot`): `{path, output?, max_side?}` |
| `ui_inspect`, `ui_elements`, `ui_click`, `ui_drag`, `ui_key`, `ui_type` | the `ui.*` commands of the same name |
| `ui_screenshot` | the window as PNG: `{max_side?}` |
| `ui_control` | any other `ui.*` command: `{method, params?}` |

Pictures are shrunk to `max_side` pixels on their longer side (960 for nodes, 1568 for the
window; 0 keeps the full size). The tools that only look are marked read-only, so a client
can run them without asking. An unknown or mistyped argument is refused with the names the
tool accepts; a failing command comes back as an error result with the app's message. The
resources `penumbra://document` and `penumbra://commands` hold what `doc_inspect` and
`command_list` return. Requests are answered one at a time, so a command that measures for a
minute holds the next one.

## The channel

JSON lines over TCP on `127.0.0.1`, port 9880 (`--port`, or `PENUMBRA_PORT` for the app and
`penumbra-cli` alike). One request per line, one reply per line:

```
{"id": 1, "method": "node.info", "params": {"path": "/noise1"}}
{"id": 1, "ok": true, "result": {...}}
```

`id` and `params` are optional. A failure answers `{"ok": false, "error": "..."}`. The channel
listens on the loopback interface only; a line that is not a JSON object with a `method`, or is
longer than 4 MiB, gets one error reply and the connection is closed.

At most 16 connections are open at once. A further one takes the place of the connection that
has waited longest for its next request: that client gets an error line, then its connection
closes. A connection in the middle of a request is never closed. When all 16 are busy, the new
connection gets the error line instead.

## Taking turns

The editor and the control channel [take turns editing](concepts.md#who-is-editing).
Read-only commands such as `node.info`, `node.snapshot`, `chan.read` and `ui.screenshot`
work at any time.

- **Group several edits.** Run `edit.begin {label?}` after 3 seconds without user edits.
  Until `edit.end`, the editor turns blue and becomes read-only. The changes form one
  entry in the change log, named by `label` if supplied. The user can take over at any
  time. After 2 minutes without a command, control returns to the user automatically.
- **Send individual edits.** Without `edit.begin`, each editing command waits for the
  same 3 seconds of inactivity and creates its own change log entry. The editor stays
  blue for 5 seconds after each edit. During this interval the user can still edit
  immediately, including via OSC, a key or a 3D mouse. The next command must then wait
  for another 3 seconds of inactivity. This works well for individual `penumbra-cli ctl`
  calls and MCP's `command_run`.
- **Apply a batch atomically.** Use `node.batch {ops}` if you need all operations to
  succeed together. If any operation fails, none of the changes take effect.

In [show mode](getting-started.md#show-mode), `show.lock` blocks edits, project changes,
writes to the project folder and the test command `gpu.simulate_loss` until `show.unlock`.
Read-only commands, `cook.play`, OSC and DMX continue to work.

You can still use `chan.press` and `node.set` to change the `value` of a control on the
show screen (with `show` ticked). These changes create no undo step. The reply includes
`"history": "none_in_show_mode"`.

## Looking at results

- `node.snapshot {path, file?, opaque?}` cooks a `tex` node (or the picture of a `geo` node) and
  writes a PNG. Its reply has the channels' minimum, maximum and mean as stored. The PNG has
  straight alpha. `opaque: true` writes the colour channels as stored and leaves alpha out: a
  picture then lies on black. A texture whose alpha is 0 everywhere but whose colour is not (a
  simulation's state, say) is written that way by itself, and the reply says `"opaque": true`.
  Without that, its PNG would be fully transparent.
- `chan.read`, `table.read` and `geo.info` read the other kinds. A press or a beat is in a channel
  for one frame only. Reads between two frames give what the frame before gave, and what is bound
  to the channel still sees every press and beat. To count them from outside, read
  something that counts: `beats`, or the `step` of the `chan.sequence` that the press moves on.
- `ui.screenshot {file?}` saves a PNG of the whole window; the other `ui.*` commands click,
  drag, type and select as a user would, by automation ids that `ui.elements` lists.
- `ui.window {position?, size?, maximized?}` says where the editor window is and moves it, in
  physical pixels of the desktop as `output.list` gives the displays; the next start opens it
  there again.
- `ui.pointer {show?, glide?, size?}` draws a mouse pointer into the window's picture, for
  screenshots and recordings, where clicks from the control channel show no cursor. `show`
  draws an arrow and a ring on each click. `glide` is a number of frames: `ui.click`,
  `ui.drag`, `ui.scroll` and `ui.hover` then move the pointer to their target over that many
  frames instead of jumping there. `ui.hover {id | x, y}` only moves the pointer and leaves it
  there, so a port shows its tooltip.

## Headless runs

```
cargo run -p penumbra -- --headless script.jsonl [--project DIR] [--software] [--size WxH] [--scale F] [--speakers] [--save]
```

This runs the editor without opening a window. The script contains one JSON object per
line. You can use any command, including `ui.*`, in the form
`{"method": ..., "params": {...}}`. Blank lines and lines beginning with `//` are ignored.

- `{"wait": seconds}` lets the show run for the specified time.
- `{"wait_for": id, "timeout": seconds}` waits until a UI element is on screen and has
  stopped moving. The timeout defaults to 30 seconds. Use this before clicking a control that appears only after
  processing finishes, such as a viewer handle or an item in the Helpers window.
- `{"resize": [width, height]}` changes the window size as if you had resized it manually.

Outside a recording, `wait` measures wall-clock time. A busy machine may render fewer
frames during the same wait. Use `wait_for` when the next command depends on a visible
result.

**Paths and replies.** In any string, `$HERE` expands to the project folder with forward
slashes. For example, this request saves an image inside the project even if you move
the whole folder.

```json
{"method": "node.snapshot", "params": {"path": "/out", "file": "$HERE/snap/out.png"}}
```

Each request prints a single line in the form `method: {json}` as soon as it finishes.

**Errors.** A node error doesn't change the run's exit code. Check the log or request
`node.list {"problems": true}`. The log reports each failure once, including the path
and type of the failed node, even if the script only requests a downstream output.
For example, a failed shader inside a component feeding `/out` might produce
`WARN ... /waves/step (tex.shader): error: ...`. Shaders compile in the background,
so the warning can appear several frames after the first evaluation.

`node.list` reports errors and warnings from each node's latest evaluation. Nodes that
haven't run yet have no results to report. A component containing a failed node at any
depth also appears in the list, with the paths of failed nodes in `errors_inside`.

**Saving changes.** Without `--project`, each run uses a fresh copy of the demo in a
temporary folder. With `--project`, the run opens the specified folder and creates
`project.ron` if there's no project there yet.

By default, changes to an existing project last only for the run. Use `project.save`
to write `project.ron` or `state.save` to save a state snapshot. The run doesn't save
`layout.ron` automatically. Requested files such as screenshots and recordings are
still written. Specify `--save` to enable autosave, saving on exit, layout and state
snapshots as in the windowed app. Older scripts can still specify `--no-save` explicitly.

**Rendering.** Use `--software` for software rendering (WARP on Windows). This is
slower but reduces differences between machines. Set `--size` in points and `--scale`
in pixels per point (0.5 to 4). For example, `--size 1280x720 --scale 2` renders the
1280 by 720 layout at 2560 by 1440 pixels, keeping the text sharp in a video.
`--size` sets the editor window only. Each node that makes a picture has its own `width` and
`height`.

**Audio.** Headless frames can take too long or arrive too irregularly for reliable
playback. By default, `out.audio` opens no audio devices. Use `--speakers` to enable
playback.

### Recording a headless run

`{"record": {"dir": "E:/rec", "fps": 30}}` in the script starts writing every drawn frame as
`frame_000000.png`, `frame_000001.png`, ... into `dir`, which must not hold frames yet.
`{"record": false}` stops; so does the end of the script. Put the frames on a timeline in a video
editor as an image sequence at the same rate.

While it records, the show clock moves by exactly one recorded frame per picture, however long a
picture takes to draw (`cook.stepping`, see below). So a recording looks the same on a fast and
a slow machine, and a sound file the show plays lines up with the frames when the editor puts
both at the start. `fps` must divide the show rate: 30 or 60 for a 60 fps show, not 25.

- `wait` and `wait_for` count show time while recording. `{"wait": 2}` records 2 seconds.
- Every frame a request takes is recorded. A `ui.drag` with 30 `steps` lasts a second at
  30 fps; with `ui.pointer {glide}` the pointer first travels to the drag's start.
- egui's own animations run at the recording's rate too.
- `marks.jsonl` beside the frames has a line per script line that took frames: its line number
  in the script, what it was (`ui.drag`, `wait`, ...) and its first and last frame. Use it to cut,
  zoom or put a caption on one step.
- `resize` is refused while recording: every frame has one size.

`cook.stepping {on?}` and `cook.step {frames?}` are the commands underneath. With stepping on,
neither the timer nor a projector's vsync moves the clock. Each `cook.step` cooks the given
number of frames at once and answers with the frame and the pass, once the GPU has drawn them. So
a read-back right after a long step does not have to wait for queued frames. Stepping off, the show
goes on from where the steps left it.
While stepping, a node that reads a picture back (`chan.from_tex`, `tex.blob_track`) waits for
the GPU. So its channels belong to the frame they were read in, however slow the GPU. Live, it
waits at most 4 ms and otherwise shows the result a frame later.

### Timing a project

This script measures how long `/out` takes per frame:

```json
{"method": "node.watch", "params": {"path": "/out"}}
{"method": "cook.thumbnails", "params": {"mode": "never"}}
{"wait": 6}
{"method": "cook.stepping"}
{"method": "cook.step", "params": {"frames": 300}}
{"method": "cook.step", "params": {"frames": 240}}
{"method": "cook.step", "params": {"frames": 480}}
{"method": "cook.stepping", "params": {"on": false}}
{"method": "cook.profile", "params": {"reset": true}}
{"wait": 9}
{"method": "cook.profile", "params": {"top": 10}}
{"method": "node.snapshot", "params": {"path": "/out", "file": "$HERE/snap/out.png"}}
{"method": "node.list", "params": {"problems": true, "recursive": true}}
```

**Milliseconds per frame.** Note the time at which each `cook.step` reply arrives. Subtract the
duration of the 240 frames from the duration of the 480 frames, then divide by 240. The first 300
frames let shaders and simulations settle. For 60 fps the result must stay below 16.7 ms.

**Expensive nodes.** `cook.profile` lists each node's CPU time (`cook_ms`) and GPU time (`gpu_ms`)
while the show runs at normal speed. A lightly loaded GPU lowers its clock, and `gpu_ms` rises. To
compare projects or machines, use the milliseconds per frame from `cook.step`.

**Check the picture.** `node.snapshot` answers with the `width` and `height` that were really
rendered. Open the PNG too: a node with an error can be fast.

- Headless runs cook only what something asks for. Without `node.watch`, `/out` does no work.
- Run one measurement at a time. Two runs share the GPU and slow each other down.
- On a laptop, note the power mode and whether it runs on mains power.

## Environment variables

| | |
|---|---|
| `PENUMBRA_PORT` | the control channel's port, for the app and `penumbra-cli` |
| `PENUMBRA_PYTHON` | the Python for script nodes (see [Scripts](scripts.md#python)) |
| `PENUMBRA_LIBRARY` | the component library folder (default `%LOCALAPPDATA%\penumbra\components`) |
| `RUST_LOG` | log detail (`info` by default; `debug`, `warn`, ...) |

The log goes to stderr, which is the console window when there is one. Selecting text in a Windows
console stops its output until you press Esc or Enter. The show runs on meanwhile. Up to 4096 log
lines wait for the console, and further ones are left out. The log then says how many.
