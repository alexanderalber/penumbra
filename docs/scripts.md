# Scripts

Use `script.python` to write a counter, implement a state machine, sort a table or
interpret OSC messages. The node calls a Python function whenever it computes its
outputs. Your function can read channels, tables and images and return channels,
a table, an image and a mesh.

NumPy works well for generating a height field, plotting data or calculating a mesh
from a formula. For per-pixel image effects, `tex` nodes and [shaders](shaders.md)
are usually faster.

## Python

Install Python 3.12 or newer if you plan to use script nodes. The rest of penumbra
works without Python. On Windows, penumbra looks for an interpreter in this order.

1. `PENUMBRA_PYTHON`: a Python directory, or a file in one.
2. The Python you chose in penumbra, if you chose one (see below).
3. The first directory on `PATH` that holds a usable Python.
4. The newest Python in the installer's default places (`%LOCALAPPDATA%\Programs\Python\Python3*`,
   `%ProgramFiles%\Python3*`).

On macOS, the first three places are the same. The last one is the newest Python from
Homebrew or python.org's installer, which penumbra also finds when you open it from Finder.
The Python that comes with Apple's developer tools can't run script nodes.

penumbra loads Python the first time a script runs. If it can't find a suitable
interpreter, the script node displays an error while the rest of the app keeps running.
Run `script.info` on the control channel to see which interpreter penumbra found or
why the search failed.

If Python is installed but the search fails, click **choose Python ...** below the error
in the node's parameter panel. On Windows, select `python.exe`. On macOS or Linux, select
`python3` or the corresponding `libpython3.XY.dylib` or `libpython3.XY.so`.
The script nodes can then run immediately. penumbra saves the choice for all projects
in `python.json` in its data folder (`%LOCALAPPDATA%\penumbra` on Windows).

You can also run `script.choose path=<file or folder>`. Omit `path` to clear the
selection and repeat the search. If a script has already run, restart penumbra to
switch interpreters. It can't replace a running interpreter.

## A script

Enter the script in `code` or set `file` to a `.py` file in the project. A file takes
precedence over `code` and reloads whenever you save it. Define a function called
`cook(cx)`. This example multiplies the current input value by an adjustable gain.

```python
PARAMS = {"gain": (1.0, 0.0, 2.0)}

def cook(cx):
    a = cx.chans[0]
    cx.out["value"] = (a.value() if a else 0.0) * cx.params["gain"]
```

What `cx` holds:

| | |
|---|---|
| `cx.chans[0]`, `cx.chans[1]` | the inputs `chan0`, `chan1`: a dict of channel name to a list of samples (the last is the value now), with `.rate` and `.value(name=None)`; `None` when unconnected |
| `cx.tables[0]`, `cx.tables[1]` | the inputs `table0`, `table1`: lists of rows of strings; `None` when unconnected |
| `cx.params` | the values of the params declared in `PARAMS` |
| `cx.time`, `cx.frame`, `cx.rate` | show time in seconds, frame number, frames per second |
| `cx.out[name] = ...` | a channel on the `out` output: a number, or a list of samples |
| `cx.out_rate` | the sample rate of `out` (default: the show rate) |
| `cx.table.append([...])` | a row on the `table` output; cells become strings, `None` empty |
| `cx.warn(text)` | a warning on the node |

Module globals retain their values between calls until the script reloads. For example,
you can store a counter in a global variable. penumbra adds the script's folder to
`sys.path` so you can import neighbouring modules. For inline `code` it uses the project
folder.

Output from `print` goes to the application log. The first 100 lines of a script all
appear. After that the log takes one line per second from each node, so a script that
prints every frame doesn't fill it. The log also says how many lines were left out.
Reloading the script starts again with 100 lines.

## Params

Declare parameters in `PARAMS` to show them under "from the script" in the panel.
You can set, bind, save and undo changes to them like any other parameter.

```python
PARAMS = {
    "gain": 1.0,                 # a float
    "speed": (2.0, 0.0, 10.0),   # default, slider min, slider max
    "count": 3,                  # an int
    "on": True,                  # a bool
    "label": "x",                # text
    "mode": ["a", "b"],          # a menu; the first entry is the default
}
```

## Pictures and meshes

Images and meshes use NumPy arrays. Run `script.info` to identify the interpreter
penumbra uses, then install NumPy with that interpreter using `python -m pip install numpy`.
If NumPy is missing, scripts that use arrays display an error. Other scripts still run.

Importing NumPy can take longer than a call may run, so penumbra imports it when the
script loads. It does so if the script mentions `numpy`, `cx.picture`, `cx.pictures` or
`cx.mesh`. If you connect an image to any other script, penumbra imports NumPy then and
calls the script once that is done.

**Outputs.** Assign an array to `cx.picture` for the `picture` output or a dictionary
to `cx.mesh` for the `mesh` output. Each output retains its last result until you
replace it, so you can update them less often than once per frame. If nothing reads an
output, penumbra skips validation and conversion for that output. The script still runs.

| | |
|---|---|
| `cx.picture` | shape `(height, width)` (grey), `(height, width, 3)` (RGB) or `(height, width, 4)` (RGBA); row 0 is the top. `uint8` is 0 to 255, floats are 0 to 1 (above 1 is brighter than white) |
| `cx.mesh["positions"]` | shape `(n, 3)`: x, y, z in metres, z up |
| `cx.mesh["indices"]` | optional, shape `(m, 3)`, integers: three vertices per triangle. Without it, every three vertices make a triangle |
| `cx.mesh["normals"]` | optional, shape `(n, 3)`. Without it, vertices shared by several triangles get the average of their normals (smooth), others the triangle's own (flat) |
| `cx.mesh["uvs"]` | optional, shape `(n, 2)`: texture coordinates, 0 to 1, origin at the top left |

**Inputs.** Images connected to `tex0` and `tex1` appear in `cx.pictures[0]` and
`cx.pictures[1]` as read-only RGBA arrays of type `float32` and shape `(height, width, 4)`.
Use `p.copy()` if you want to modify an input image `p` and return it.

The node reads each new image back from the GPU. At 512 by 512 pixels this adds about
4 milliseconds per image, mostly waiting for the GPU. Unchanged images need no
readback. Inputs are limited to 2048 by 2048 pixels. Resize larger images first with
`tex.resolution` or `tex.fit`.

**Colour.** The `values` parameter controls how penumbra interprets image data.

- `color` (default) interprets `uint8` as sRGB, like a PNG, and floats as linear light.
  Both use straight alpha. Inputs arrive as linear floats with straight alpha.
  Fully transparent pixels have zero colour values.
- `data` preserves the stored numbers, including colour values where alpha is 0.
  Use this for height maps, positions and masks.

**Limits.** Output images can be up to 8192 pixels on either side and 8.4 million
pixels in total, enough for 4K UHD. Meshes can contain up to 1,048,576 vertices and
2,097,152 triangles. The node reports invalid shapes or types, NaN positions and
indices beyond the last vertex.

This example generates an image of concentric rings and a mesh shaped like a wavy sheet.

```python
import numpy as np

y, x = np.mgrid[0:256, 0:256] / 256 - 0.5
u, v = np.meshgrid(np.linspace(0, 1, 50), np.linspace(0, 1, 50))
i = np.arange(50 * 50).reshape(50, 50)
a, b, c, d = i[:-1, :-1], i[:-1, 1:], i[1:, :-1], i[1:, 1:]
cells = np.concatenate([np.stack([a, c, b], -1), np.stack([b, c, d], -1)]).reshape(-1, 3)

def cook(cx):
    rings = np.sin(40 * np.hypot(x, y) - 3 * cx.time) * 0.5 + 0.5
    cx.picture = (rings * 255).astype(np.uint8)
    z = 0.1 * np.sin(8 * u + cx.time)
    cx.mesh = dict(positions=np.stack([u - 0.5, 0.5 - v, z], -1).reshape(-1, 3),
                   indices=cells, uvs=np.stack([u, v], -1).reshape(-1, 2))
```

Wire `picture` into a viewer or a material's `texture`, and `mesh` into `geo.assign_material`
and `tex.render`. The [python-pictures](../examples/python-pictures/README.md) example does
both.

## When it runs

Use `cook` to choose when to run the script.

- `on change` runs the script when an input or parameter changes. In this mode
  `cx.time` is `None`.
- `every frame` runs the script on every frame.
- `auto` (default) runs the script every frame if the code mentions `time` or `frame`,
  even in `import time`. Otherwise it runs only on changes.

## Errors and limits

The node reports errors with the line number in the script. If a new version fails
to load, the last working version continues to run.

When a call exceeds `timeout` (100 ms by default), penumbra tries to interrupt it. A
busy computer can cause this once in a while, so the node tries again after a pause.
Meanwhile its outputs keep their last values, and its error says how long the pause is.

| Timeouts in a row | What happens |
|---|---|
| 1 | tries again after 1 s |
| 2 | tries again after 10 s |
| 3 | tries again after 100 s |
| 4 | tries again after 1000 s |
| 5 | stays stopped until you change the script or `timeout` |

A call that ends in time starts the count again. The pauses return to 1 s once the
script has run for 100 s without a timeout. A script that hangs now and then therefore
never stops for good, but it also gets the longer pauses.

The pauses are longer when a call blocks Python for longer: at least 10 times as long
as the call for the first pause, and at least 100 times as long for the next ones.
With `timeout` at 1 s, the first two pauses are 10 s and 100 s. If penumbra can't interrupt
the call, the pause starts once the call has returned.

Module globals keep their values when a call is interrupted. The call can end at any
line, so a global it was changing may be half updated. The results of the interrupted
call are lost. Code in `finally` and `with` blocks still runs. If your script changes
several globals that belong together, compute the new values first and assign them at
the end.

Import modules at the top of the script. Loading may take up to 10 seconds, but an import
inside `cook` counts towards `timeout`. Some modules stay unusable until penumbra
restarts if their import is interrupted.

Scripts run without a sandbox and have full access to Python. A call to `os._exit`
or a crash in a C extension can terminate penumbra. All scripts share one Python
thread. If a script blocks in C code or `time.sleep`, penumbra can't interrupt it.
Other scripts must wait for the call to return.

Each call adds a few hundredths of a millisecond to the script's own running time.
A 512 by 512 image or a mesh with 10,000 vertices adds about 2 milliseconds per call.

