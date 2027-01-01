# Shaders

`tex.shader` runs a WGSL shader from a file in the project directory. When you save
the file, penumbra recompiles it on a separate thread so the show can continue. If
compilation fails, the last working version keeps running and the node displays the
compiler's message.

If the shader has never compiled, the node produces no image. Downstream nodes may
still produce a plausible result without that input. Check the node for errors even
if the final image looks right.

A missing file, an invalid header, a parameter name that conflicts with a built-in
parameter or a compiler error can all prevent the shader from loading. The log records
the error once with the node's path. Run `node.list {"problems": true}` to list affected
nodes and their messages, including nodes inside components.

## A first shader

Save this shader as `rings.wgsl` in your project directory. Set `file` on `tex.shader` to
`rings.wgsl` and connect an image to `in0`. You should see rings moving outwards across
the image.

```wgsl
// Rings over the input, moving outwards. Edit and save: the node reloads.
// @param rings float = 6 1..30 -- rings across the image height
// @param tint color = [1, 0.8, 0.6, 1]
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let src = textureSampleLevel(in0, pn_clamp, v.uv, 0.0);
    let p = (v.uv - 0.5) * vec2f(pn.resolution.x / pn.resolution.y, 1.0);
    let ring = 0.5 + 0.5 * cos(length(p) * params.rings * 6.2831853 - pn_time.seconds * 2.0);
    return vec4f(src.rgb * params.tint.rgb * ring, src.a);
}
```

The fragment entry point `main` takes a `PnVertex` and returns linear RGBA with
premultiplied alpha. Values above 1 are preserved. To write to arbitrary pixels, use
a compute function for `main` (see [Compute shaders](#compute-shaders)).

For a single expression, use `tex.math`: you type it into a param and need no file.

## Params

Declare a parameter with a comment starting with `// @param`. It appears under "from
the shader" in the parameter panel. You can edit it, bind it to a channel, save it and
undo changes just as you would for a built-in parameter.

Two kinds of name conflict prevent the shader from loading.

- **Built-in parameters.** The node already uses `file`, `resolution`, `width`, `height`,
  `keep_size`, `iterations`, `format` and `bypass`. For example, use `line` for a line
  width to avoid a conflict with `width`. The error message lists the built-in names.
- **Reserved words and keywords in WGSL.** Each parameter becomes a field named
  `params.<name>`, so names such as `active`, `type`, `target`, `static`, `super`, `loop`
  and `default` are invalid. The error message identifies the offending word.

Other `// @word` comments are ordinary comments (`// @todo`, `// @@LAB@@`). A word close to a
header refuses the shader, since the param it meant to declare would be missing: `// @parm`,
`// @Param`, `// @params`.

```
// @param <name> <kind> [= <default>] [<min>..<max>] [-- <doc>]
```

| kind | in WGSL (`params.<name>`) |
|---|---|
| `float` | `f32` |
| `int` | `i32` |
| `bool` | `u32`, 0 or 1: write `if params.flag != 0u`; `if params.flag` does not compile |
| `vec2`, `vec3`, `vec4` | `vec2f` to `vec4f` |
| `color` | `vec4f`, linear, straight alpha |
| `choice(a\|b\|c)` | `i32`, plus a constant per entry: `const <name>_a: i32` |
| `palette` | `PnPalette`: `count`, and up to 32 colours, linear, straight alpha, read with the functions below (see [Palettes](concepts.md#palettes)) |

The default is JSON (`1.5`, `[1, 0, 0, 1]`, `true`), a bare word for a choice, a name or hex
colours for a palette (`blood`, `31aaa9 f8e0a4`); without one it is zero, false, the first
choice or no palette (`count` 0, every colour transparent black). The range is the slider's; typed values may go beyond it.
Examples:

```wgsl
// @param scale float = 4 1..32 -- cells per image height
// @param octaves int = 3 1..8
// @param invert bool
// @param mode choice(add|multiply|screen) = multiply
// @param look palette = blood -- the faces' colours
```

A palette param is read with three functions of the prelude: `pn_palette(params.look, i)` is
colour `i` (wrapping, so any index is safe), `pn_colormap(params.look, t)` blends along the
colours for `t` 0..1 (a gradient), `pn_band(params.look, t)` cuts 0..1 into equal bands, one
per colour. `params.look.count` says how many colours there are; 0 means none was given, which
a shader can take as "use the colour params instead":

```wgsl
// @param c0 color = [1, 0.5, 0.2, 1]
// @param look palette -- instead of c0 and the rest
fn colour(i: i32) -> vec3f {
    if (params.look.count > 0) {
        return pn_palette(params.look, i).rgb;
    }
    return params.c0.rgb;
}
```

`// @group <name>` puts the params declared after it in a section of that name, folded away
until opened; `// @group` alone goes back to the main rows:

```wgsl
// @param scale float = 4 1..32
// @group detail
// @param warp float = 0 0..1
// @param grain float = 0 0..1
```

`// @density 0.5` tells the [resolution analysis](helpers.md#resolution) how much input
resolution the shader needs per unit of its output's: 1 by default, 2 when it magnifies by 2,
0.5 when it shrinks.

## What a shader can use

A prelude is added to every shader (after it, so line numbers in errors stay yours):

```wgsl
struct PnVertex { @builtin(position) pos: vec4f, @location(0) uv: vec2f }  // uv: 0..1, top left
var<uniform> pn: PnFrame;          // pn.resolution (pixels), pn.texel (1 / resolution),
                                   // pn.iteration, pn.iterations (see Several steps per frame),
                                   // pn.grid (see Compute shaders)
var<uniform> pn_time: PnTime;      // pn_time.seconds, pn_time.frame (show time)
var<uniform> params: Params;       // one field per declared numeric param
var in0, in1, ..., in7: texture_2d<f32>;      // inputs, transparent black when unconnected
var pn_clamp, pn_repeat, pn_mirror: sampler;  // linear filtering, three edge modes
fn pn_noise(p: vec3f, seed: u32) -> f32       // gradient noise, about -1..1, the same on every GPU
fn pn_value_noise(p: vec3f, seed: u32) -> f32
fn pn_cycle(rate: f32) -> f32                 // 0..1, `rate` times per second (see Motion in a long show)
fn pn_drift(rate: f32) -> PnDrift             // .cell (i32) + .part (f32): show time * rate
fn pn_noise_at(cell: vec3i, part: vec3f, seed: u32) -> f32        // pn_noise(cell + part, seed)
fn pn_value_noise_at(cell: vec3i, part: vec3f, seed: u32) -> f32
fn pn_hash(p: vec3u) -> vec3u                 // PCG3D
fn pn_unpremultiply(c: vec4f) -> vec4f
fn pn_luma(rgb: vec3f) -> f32                 // Rec. 709 weights, linear light
fn pn_extend(t: texture_2d<f32>, uv: vec2f, mode: i32) -> vec4f
                                              // 0 hold, 1 zero, 2 repeat, 3 mirror outside 0..1
fn pn_area(t: texture_2d<f32>, s: sampler, uv: vec2f, footprint: vec2f) -> vec4f
                                              // mean over `footprint` source texels (downscaling)
fn pn_palette(p: PnPalette, i: i32) -> vec4f  // a palette param's colour i, wrapping
fn pn_colormap(p: PnPalette, t: f32) -> vec4f // 0..1 along its colours, blended
fn pn_band(p: PnPalette, t: f32) -> vec4f     // 0..1 in equal bands, one per colour
```

A shader that reads `pn_time` cooks every frame; one that does not cooks only when its inputs
or params change.

**Inputs.** The node has up to 8 inputs, `in0` to `in7`. It shows every input up to the highest
one that is wired or that the shader reads, and one free input after them. Wire the free
input, and the next one appears. An input the shader reads stays
visible while nothing is wired there, once the shader has compiled. An unwired input reads as
transparent black.

A shader that reads the time through `pn_cycle` or `pn_drift` cooks every frame as well.

`pn_hash` returns three numbers, a `vec3u`: `.w` does not compile. For more random numbers,
hash its result again: `pn_hash(h ^ vec3u(7u))`.

## Motion in a long show

`pn_time.seconds` is a 32-bit float, and the longer the show runs, the coarser it gets. It moves
in steps of 8 ms after 18 hours, 16 ms after 36 hours and 31 ms after 73 hours. A frame at
60 fps lasts 17 ms, so motion computed from `pn_time.seconds` stutters from the second day on.
For an evening it is fine. A shader that runs for days takes its motion from one of these
functions, which stay exact:

| Motion | Up to a day | For days |
|---|---|---|
| a wave | `sin(6.2831853 * pn_time.seconds * rate)` | `sin(6.2831853 * pn_cycle(rate))` |
| a wave whose speed is an angle | `cos(pn_time.seconds * w)` | `cos(6.2831853 * pn_cycle(w / 6.2831853))` |
| a position that repeats | `fract(pn_time.seconds * rate)` | `pn_cycle(rate)` |
| a loop of `n` seconds | `pn_time.seconds % n` | `n * pn_cycle(1.0 / n)` |

`pn_cycle(rate)` runs from 0 to 1 `rate` times per second, and backwards for a rate below 0. Do
not multiply its result by a speed: the product jumps each time the cycle starts again. Put the
speed into the rate, and give each wave a `pn_cycle` of its own.

Noise never repeats, so a cycle would jump there. `pn_drift(rate)` gives the way moved in two
numbers, whole cells and the part of a cell, and `pn_noise_at` takes both. This noise changes
`speed` cells per second:

```wgsl
let way = pn_drift(params.speed);
let p = v.uv * params.scale;
let n = pn_noise_at(vec3i(vec2i(floor(p)), way.cell), vec3f(fract(p), way.part), 1u);
```

For several octaves, call `pn_drift` once per octave, with the octave's own rate.

- `pn_time.frame` is a whole number on every frame. Beyond 16777216 (77.7 hours at 60 fps) it
  goes back to 8388608, again every 38.8 hours. Random numbers and odd and even frames go on as
  before; a motion computed from the frame jumps there.
- Material shaders and `pts.shader` have the same functions. `time` in `pts.shader` is
  `pn_time.seconds` and gets as coarse.
- A param is a 32-bit float too. A channel that counts up for days, such as `seconds` of a
  `chan.clock`, stutters when it is bound to one. Channels themselves count in 64 bits, so wrap
  the value first, with a `chan.math` set to `modulo`. The shader must not jump at the wrap.

## A program over points (`pts.shader`)

Use `pts.shader` to run WGSL code once per point in a `pts` input. This corresponds to
TouchDesigner's GLSL POP. Like `tex.shader`, the node reloads the file when you save it
and keeps the last working version if compilation fails. The following shader,
`wave.wgsl`, displaces the points of a grid to form a wave.

```wgsl
// @write position
// @param height float = 0.1
fn main() {
    position.z += sin(position.x * 6.283 + time) * params.height;
}
```

**Attributes.** `// @write position` names an attribute the program changes. Inside `main` it
is a variable holding the point's value; what `main` leaves in it goes out. `// @read normal`
names one the program only reads. TouchDesigner's names work too: `// @write P`. An attribute
penumbra does not know needs a type and may have a default: `// @write heat float = 0`. Types
are `float`, `vec2`, `vec3`, `vec4`, `int` and `uint`. A missing attribute reads as its default
(position 0, color white, scale 1). The node passes every attribute the program does not write
on unchanged.

**What `main` sees besides the attributes.** `index` (the point's place, from 0), `count`,
`index01` (0 at the first point, 1 at the last), `time`, `dt` (the length of a frame in
seconds), `frame`, `rand(k)` and `rand3(k)` (random numbers in 0..1, the same for a point and
`k` every time), `rand_key(key, k)` and `rand3_key(key, k)` (the same, keyed by a whole number
of yours instead of the place: `rand_key(id, 0u)` keeps a particle's number while the particles
before it die), `params.<name>`, and from the prelude above `pn_noise`, `pn_hash` and the
pictures on the inputs `pic0` and `pic1`: `textureSampleLevel(pic0, pn_clamp, uv, 0.0)`.

**Neighbours.** A line `// @neighbors 0.2` lets `main` walk the points within 0.2 m of its
point. The radius may also name a float param of the program: `// @neighbors reach`. A walk:

```wgsl
// @read position
// @read velocity
// @write force
// @neighbors 0.3
fn main() {
    var n = near_begin(position, index);
    while near_next(&n) {
        force += (velocity_at(n.index) - velocity) * 0.5;
    }
}
```

`n.index`, `n.position` and `n.distance` describe the neighbour found; the point itself is never
one. `<name>_at(j)` reads point `j`'s value of any attribute the header declares. The node builds
a grid of cubes as wide as the radius over its input every frame. A point looks at no more than
64 points of each cube around it; a second number raises that: `// @neighbors 0.3 256`. The
neighbours come in no particular order, the same order every frame.

**Limits.** Each attribute read takes one storage buffer, each one written another, and
neighbours two more. A GPU gives a program 7 to 15 of them; more is an error that says so. Names
starting with `pn_` and the names in the list above cannot be attributes, nor can `near_begin`,
`near_next`, `near_radius` and `Near`.

For one line of arithmetic, `pts.math` takes the expression as a param instead of a file, and so
does `tex.math` for pictures.

## On Windows (Direct3D 12)

On Windows penumbra draws with Direct3D 12. naga first checks the WGSL, then translates it to
HLSL for one of Direct3D's compilers. The Windows package ships DXC (`dxcompiler.dll` beside
`penumbra.exe`). Without that file penumbra uses the older FXC, which compiles a shader up to
ten times slower the first time. The environment variable `WGPU_DX12_COMPILER=fxc` picks FXC on
purpose, for a comparison. Some shaders pass naga and fail in the compiler or on the GPU:

- **The compiler refuses the shader.** The node then shows its message. Its line numbers count lines of
  the HLSL, not of your file. The usual cause is a `return` inside `switch` cases or loops
  (`X3507: Not all control paths return a value`, `X4000`, `X8000`). Give the function one
  result variable, use `if` and `else if`, and `return` once at its end. A node that reads the
  refused one has no picture either; `node.snapshot` of it names the refused node.
- **An array read by a loop index is slow under DXC.** A raymarcher kept a rotation per shape in
  a `var<private>` array and read `slot_axes[i]` at every step: 13 ms a frame at 1920 x 1080
  under DXC, 2.6 ms under FXC. A copy of the array inside the function was slower still. Work
  the value out from `i` in the loop instead (place, turn, size from `i` and the time). The
  same shader then took 2.3 ms under DXC. A palette colour costs more to work out again; one
  array of colours cost little. The cost grows with the number of arrays a loop reads this
  way, not with their size. `tex.shader`, `mat.shader` and `pts.shader` warn from four reads
  per index on, on every system: a matrix counts once per column, every other array once. The
  warning names each array and the line of its first read.
- **`atan2(0.0, 0.0)` is NaN**, and NaN spreads through a feedback loop to every pixel. Guard
  it: `select(0.0, atan2(g.y, g.x), dot(g, g) > 1e-8)`.
- **`pack2x16float` and `unpack2x16float` do not compile** (naga wants a capability penumbra does
  not ask for). To round `x` to the nearest half float by hand:
  `let b = bitcast<u32>(x); let h = bitcast<f32>((b + 0xfffu + ((b >> 13u) & 1u)) & ~0x1fffu);`

## Size

The node's `resolution` param: `input` takes the size of `in0` (`width` and `height` while
`in0` is unconnected), `custom` always uses `width` and `height`.

## Several steps per frame

Simulations such as reaction-diffusion, waves and cellular automata often need several
steps per frame. Set `iterations` under "more" to the number of steps. This corresponds
to Passes in TouchDesigner.

- The first pass reads the connected image on `in0`. Each subsequent pass uses the
  previous pass's output as `in0`.
- If the shader has [several outputs](#several-outputs), each output feeds the input
  with the same number on the next pass. For example, `out1` feeds `in1`.
- Other inputs, parameter values and `pn_time` stay constant across passes.
- The node outputs the result of the last pass.
- `pn.iteration` is the pass's number, from 0. `pn.iterations` is the count. Schemes that
  alternate between passes, such as red-black relaxation, read them.

A simulation loop: a `tex.feedback`, into one `tex.shader` with `iterations` 8, the shader back
into the feedback's `previous`. Each pass costs as much as one more node with the same shader.
`iterations` is held between 1 and 64.

**Steps from a channel.** `iterations` can be bound like any number param, for example
`node.bind {param: "/step.iterations", from: "/speed"}`. A pass that returns `in0` unchanged
still costs a full pass. Bind the count to what a look needs, rather than running 64 passes and
skipping most of them in the shader.

**Pause.** Bind the node's `bypass` (under "more"; TouchDesigner's Bypass flag) to the
simulation's pause. While it is on, the output is `in0` as it is and no pass runs. With several
outputs, `out1` is `in1`, and so on. In a loop
through a `tex.feedback`, `in0` is the step's own last frame, so the state stands and costs
nothing; when `bypass` goes off, the passes carry on from it. While `in0` is unwired, the shader
runs as usual. A shader that does not compile still says so while bypassed. Without any version
that compiled, the node is in error, and the component around it turns red. With an older version
that compiled, the node passes `in0` on and shows the compiler's message as a warning.

**Size.** Every pass renders at the output's size. With `resolution` `custom` only the first pass
reads the wired `in0`, at its own size; later passes read an `in0` of the output's size. Take
the size from `textureDimensions(in0)` in each pass.

## Several outputs

To write several images in a single pass, return a struct with a field for each image.
You can write up to four images in `8` or `16f` format, or two in `32f`.
This corresponds to "# of Color Buffers" on TouchDesigner's GLSL TOP.

```wgsl
struct Out { @location(0) colour: vec4f, @location(1) depth: vec4f }

@fragment
fn main(v: PnVertex) -> Out {
    let c = textureSample(in0, pn_clamp, v.uv);
    return Out(c, vec4f(vec3f(pn_luma(c.rgb)), 1.0));
}
```

- **Names.** `@location(0)` is the output `out`, as with one picture. `@location(1)` to
  `@location(3)` are `out1` to `out3`. Wires from `out` stay when a shader grows more outputs.
- **What shows.** The node shows every output up to the highest one the shader writes or that is
  wired. Until the shader has compiled, only `out` and the wired ones show.
- **Unwritten.** A wired output the shader does not write reads as transparent black. The wire
  stays, so it works again once the shader writes that output.
- **Format.** All outputs have the node's `format`. Together they may take 32 bytes a pixel: 4
  outputs in 8 or 16f, 2 in 32f. More is an error on the node.
- **Cost.** One pass writes all outputs. Each output takes the memory of one picture.

A simulation with two fields (reaction-diffusion with separate chemicals, a velocity and a
dye) keeps both in one node. Wire one `tex.feedback` into `in0` and another into `in1`. Wire
`out` into the first feedback's `previous` and `out1` into the second's. With `iterations`, each
pass hands both fields to the next.

## Compute shaders

A fragment shader returns a colour for the current pixel. A compute shader can calculate
where to write each result. This lets you plot points from a texture of positions, draw a
histogram or grow a pattern from seeds.

The node selects the mode from the declaration of `main`. Save a file with a compute entry
point to run it in compute mode. Change `main` back to a fragment function to switch back.
In TouchDesigner's GLSL TOP the corresponding mode is "Compute Shader".

In `dots.wgsl`, each texel of `in0` holds a position in pixels. You can supply these
positions with `tex.from_pts`. The shader draws a white dot at each position.

```wgsl
// @dispatch in0
// @param size float = 2 1..8 -- the dot's radius in pixels
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) id: vec3u) {
    if (any(id.xy >= pn.grid)) {
        return;
    }
    let p = textureLoad(in0, vec2i(id.xy), 0);
    let r = i32(params.size);
    for (var y = -r; y <= r; y++) {
        for (var x = -r; x <= r; x++) {
            textureStore(out0, vec2i(p.xy) + vec2i(x, y), vec4f(1.0));
        }
    }
}
```

- **Outputs.** `out0` to `out3` are the node's outputs `out` to `out3`, as write-only storage
  textures. `textureStore(out0, pixel, colour)` writes one pixel; a pixel outside the picture is
  not written. The node shows the outputs the shader writes, as with
  [several outputs](#several-outputs).
- **Cleared first.** Every output starts as transparent black in every pass. A pixel the
  shader does not write stays transparent black.
- **How many invocations.** Without a header line, one invocation runs per output pixel. With
  `// @dispatch in0` one runs per texel of `in0` (any input, `in0` to `in7`), and none while
  that input is unwired. With `// @dispatch 1000` 1000 run, along x. `pn.grid` holds the
  invocations along x and y. The GPU runs them in whole workgroups, so a few more may start:
  return when `id.xy` reaches `pn.grid`, as above.
- **Workgroup size.** `@workgroup_size(8, 8)` suits a shader that runs per pixel,
  `@workgroup_size(64)` one that runs along x. The third size must be 1. A size larger than
  the GPU takes, or more workgroups than it dispatches, is an error on the node.
- **Inputs, params and time** are the same as in a fragment shader. `pn.resolution` is the
  output's size.
- **Sampling.** A compute shader has no derivatives. `textureSample`, `dpdx`, `dpdy`, `fwidth`
  and `discard` do not compile; the error says so. Read inputs with
  `textureSampleLevel(in0, pn_clamp, uv, 0.0)` or `textureLoad(in0, pixel, 0)`.
- **Overlaps.** Two invocations that write the same pixel leave one of the two values; which
  one is undefined and may change from frame to frame. There are no atomics. For sums of
  points, such as density or a histogram, use `tex.scatter`, which adds them up.
- **`iterations`** works as in a fragment shader: `out0` of a pass is `in0` of the next, and
  so on. With `// @dispatch in0`, later passes run per pixel of `out0` of the pass before.
- **`format`.** 16f and 32f are written directly. With 8 the shader writes half floats, and
  the node copies them into the 8-bit output: values clip to 0 to 1 there.

## A step of several nodes

Use `iterations` to repeat a single shader. To repeat a sequence of nodes, set `repeat`
on the loop's `tex.feedback`. For example, one node might move agents, a `tex.scatter`
might draw them and a shader might spread their trails.

With `repeat` set to 4, every node in the loop runs four times per frame. Each pass reads
the result of the previous pass through the feedback node. These rules determine which
nodes repeat.

- Every node on a path from the feedback to the node wired into its `previous`. A path follows
  wires, bindings and the node a `tex.select` names. It does not pass through another `previous`
  input.
- Another feedback joins the loop when its `previous` is wired straight from a node of the loop
  and its output feeds the loop. physarum's `agents_loop` joins this way. The nodes between that
  feedback and the loop join with it.
- A feedback that reads the loop through other nodes stays outside, for example an echo of the
  finished picture fed back into the simulation. It cooks once per frame, and every run sees
  what it held of the loop at the end of the frame before. To run such a feedback with the
  loop, set its `repeat` too.
- Nodes outside the loop cook once per frame: the inputs it reads and the nodes that read its
  result. Those see the last run.
- Loops that share a node run together, as often as the largest `repeat` among their
  feedbacks says. A loop the step only reads from keeps its own count.
- `pn_time` and every `chan.clock` are the same in all runs. A shader that needs different
  random numbers per run uses `pn.iteration`: it counts the passes of the frame over all runs,
  and `pn.iterations` is their total (`repeat` times `iterations`). With `repeat` 1 both are as
  before.
- A shader that adds a time step per cook adds it in every run. Divide by `pn.iterations`, or
  keep the time in the state.
- A `chan.from_tex` on the loop reads back in every run. Put measurements after the loop.
- A paused clock stops the runs: the loop stands as without `repeat`. A locked feedback holds
  its own picture. The other feedbacks of the loop still run `repeat` times; with every
  feedback of the loop locked, the loop stands.
- A component `reset` runs the loop once in that frame, so a held key keeps it at its start.
- Cost: the loop's nodes `repeat` times. `repeat` is held between 1 and 64 and can be bound,
  for example to a component's `steps`.

TouchDesigner runs a Feedback TOP loop once per frame. For several steps it offers a GLSL TOP's
passes for one shader, or copies of the step network side by side. `repeat` does the second
without copies.

## Precision: 8, 16f or 32f

By default, nodes exchange RGBA images with 16-bit floating-point channels (`16f`).
That gives about three decimal digits of precision. Between 1 and 2, adjacent values
are 1/1024 apart. Small changes to a simulation's state can round away at each step.
For example, waves may gradually lose energy or a temperature near 1 may stop falling.

**Higher precision.** On the node that writes the simulation state, set `format` under
"more" to `32f`. This corresponds to Pixel Format in TouchDesigner. Each channel now has
about seven decimal digits of precision. If `iterations` exceeds 1, all passes use `32f`.
`tex.feedback` preserves the 32-bit values both in memory and in its state file.

- **Cost:** twice the memory, 16 bytes a pixel. Each pass writes twice the bytes, which matters
  for large pictures and many passes.
- **Where it ends:** nodes that read the picture take it at full precision. A `tex.cache`
  keeps it only with its own `format` at 32f. `chan.from_tex` reads it back as half floats. Recordings, Spout, NDI, outputs
  and thumbnails end in 8 or 16 bits anyway. `node.snapshot` computes its stats from the
  32-bit values.
- **Display:** keep `16f` on the nodes that draw the state for the audience. Only the state
  needs 32f.
- **Fallback:** a GPU that cannot filter or render 32-bit floats gets `16f`, with a warning on
  the node. Most desktop and laptop GPUs can.

**`format` 8.** 8 bits per channel take half the memory of 16f, 4 bytes a pixel. Use it for
large pictures that stay between black and white: a background, a mask, a still layer. Values
below 0 and above 1 are clipped. Brighter than white, negative values and data such as
positions or displacement maps get lost. The values are stored sRGB-encoded, so dark tones keep
finer steps than bright ones. The next node still reads linear values. 8 is no use for
simulation state.

**Other nodes.** The built-in single-pass nodes have the same `format` param: `tex.level`,
`tex.noise`, `tex.composite`, `tex.constant` and the other filters and generators. So do
`tex.blur`, `tex.bloom`, `tex.erode`, `tex.dilate`, `tex.math`, `tex.ramp`, `tex.text` and `tex.layer`. A node with
several passes keeps 16f between them, and only its output takes the format. A format other
than 16f compiles once in the background. Until it is ready, the node writes the format it had
before, 16f for a new node.

**Caches.** `tex.cache` keeps its frames in its own `format`, whatever its input writes. In 8 it
keeps twice the frames in its 2 GiB. A held 32f simulation state needs 32f on the cache too.
`tex.time_machine` has its own `precision` param for its frames instead.

**Without the param.** `tex.image_file` keeps the precision of its file: an EXR of 32-bit
floats stays 32f. `tex.null`, `tex.select`, `tex.switch` and `tex.feedback` pass their input on
as it is. A switch's crossfade between two inputs is 16f. Renders, simulations, scans, mapping and live inputs keep their own formats.

## Material shaders

Use `mat.shader` to define a material in WGSL. Like TouchDesigner's GLSL MAT, it controls
the appearance of geometry. Apply it with `geo.assign_material` as you would any other
`mat` node. As with `tex.shader`,
saving the file reloads the shader. If compilation fails, the last working version stays
in use. The example `bumps.wgsl` displaces a sphere's surface with noise and colours it
by height.

```wgsl
// @param height float = 0.15 0..1
// @param low color = [0.1, 0.2, 0.8, 1]
// @param high color = [1, 0.85, 0.3, 1]
fn pn_vertex(v: PnModelVertex) -> PnModelVertex {
    var o = v;
    o.position += v.normal * params.height * pn_noise(v.position * 3.0, 0u);
    return o;
}
fn pn_surface(s: PnSurfaceIn) -> PnSurface {
    var o = pn_material(s);
    let t = clamp(0.5 + s.position.z, 0.0, 1.0);
    o.color = vec4f(mix(params.low.rgb, params.high.rgb, t), 1.0);
    return o;
}
```

**The hooks.** The file defines one of them or both. `pn_vertex` moves a vertex in the model's
own space, before the geometry is placed and before copies (instances) are placed.
`pn_surface` says how the surface looks at a pixel. Without either hook the node draws as its
own params say.

```wgsl
struct PnModelVertex { position: vec3f, normal: vec3f, uv: vec2f, instance: u32 }
struct PnSurfaceIn {
    uv: vec2f, position: vec3f,  // position in the world, metres, z up
    normal: vec3f,               // unit, turned towards the viewer
    view: vec3f,                 // unit, from the surface to the viewer
    texture: vec4f,              // the texture input there, white without one
    part: u32,
    glow: f32,                   // the copy's factor for emit, already in pn_material(s)
}
struct PnSurface {
    color: vec4f,      // linear, premultiplied; alpha below 1 is see-through, 0 cuts the surface out
    lighting: u32,     // PN_UNLIT, PN_PHONG or PN_PBR
    normal: vec3f,     // the normal the lights see, in the world
    emit: vec3f, specular: vec3f, shininess: f32, metallic: f32, roughness: f32,
}
```

`pn_material(s)` returns the surface the node's own params make: `color` times the texture,
`lighting`, `specular` and the rest. Start from it and change what you need.

**What else the file can use.** `params.<name>` for every `// @param` line, `pn_time.seconds`
and `pn_time.frame`, `pn_noise` and `pn_hash` as in the prelude above. Pictures wired to the
inputs `pic0` to `pic3`: `textureSample(pic0, pn_repeat, s.uv)` in `pn_surface`,
`textureSampleLevel(pic0, pn_clamp, v.uv, 0.0)` in `pn_vertex`. An unwired picture reads as
white. A file that reads `pn_time` cooks every frame.

**What follows by itself.** Shadows fall from the moved shape and leave out what alpha cuts
away. Copies from `geo.instance` or `geo.tex_instance` each run the hooks; `v.instance` is the
copy's number. The copy's opacity fades whatever `pn_surface` returns. With `sheet_columns` and
`sheet_rows`, `s.texture` is the copy's own tile, while `s.uv` still runs from 0 to 1. The pictures
`pic0` to `pic3` are not cut into tiles. The render's `data` output shows the moved shape and its distances.

**Limits.**

- Lines drawn as ribbons (`geo.from_pts`) skip `pn_vertex`.
- The params take at most 256 bytes: 16 `vec4f`. Palette params are refused.
- `// @dispatch` is refused: there is no compute `main`.
- The first compile takes a moment, up to seconds on Direct3D. Until then the geometry shows
  the node's own material, plainly. A render with `cull` on, with wireframes beside it, or
  without `antialias` needs further pipelines. They build in the background when first used,
  and the plain material stands in until they are ready.
- The node's own params cannot be names of `// @param` lines: `file`, `color`, `lighting`,
  `specular`, `shininess`, `metallic`, `roughness`, `emit`.

A file that never compiled fails the node. Line numbers in the message count the lines of your
file.

## From Shadertoy and GLSL

Compare Shadertoy's default GLSL template with the equivalent WGSL shader in penumbra.

```glsl
void mainImage(out vec4 fragColor, in vec2 fragCoord) {
    vec2 uv = fragCoord / iResolution.xy;
    vec3 col = 0.5 + 0.5 * cos(iTime + uv.xyx + vec3(0, 2, 4));
    fragColor = vec4(col, 1.0);
}
```

```wgsl
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let fragCoord = vec2f(v.pos.x, pn.resolution.y - v.pos.y);
    let uv = fragCoord / pn.resolution;
    let col = 0.5 + 0.5 * cos(pn_time.seconds + uv.xyx + vec3f(0.0, 2.0, 4.0));
    return vec4f(pow(col, vec3f(2.2)), 1.0);
}
```

Three differences matter in every port:

- **Pixels count from the top.** `v.pos.xy` is the pixel position with 0 at the top left.
  Shadertoy's `fragCoord` has 0 at the bottom left. The first line above flips it, so the rest
  of the code stays as it was.
- **Colours are linear.** Shadertoy writes its numbers straight to the screen. penumbra takes
  them as light and encodes them for the display, so a ported shader looks pale.
  `pow(col, vec3f(2.2))` at the end brings back the look it had on Shadertoy.
- **Alpha is premultiplied.** For a transparent part, multiply the colour by the alpha:
  `vec4f(col * a, a)`. A shader whose alpha stays 1 needs nothing.

The names:

| Shadertoy | penumbra |
|---|---|
| `iTime` | `pn_time.seconds`: show time, stands still while the clock is paused |
| `sin(iTime * w)` in a show that runs for days | `sin(6.2831853 * pn_cycle(w / 6.2831853))`, see [Motion in a long show](#motion-in-a-long-show) |
| `iFrame` | `pn_time.frame` (an `f32`) |
| `iResolution.xy` | `pn.resolution` (a `vec2f`) |
| `fragCoord` | `vec2f(v.pos.x, pn.resolution.y - v.pos.y)` |
| `fragCoord / iResolution.xy` | `vec2f(v.uv.x, 1.0 - v.uv.y)`; `v.uv` itself runs from the top left |
| `iMouse.xy` | `params.mouse * pn.resolution`, with `// @param mouse vec2` bound to a `chan.mouse_in`'s `x` and `y` (they count from the bottom left, as Shadertoy does) |
| `iChannel0` to `iChannel3` | `in0` to `in3`, wired into the node |
| `texture(iChannel0, uv)` | `textureSampleLevel(in0, pn_repeat, uv, 0.0)`, with `uv` from the top left; `pn_clamp` and `pn_mirror` for the other edge modes |
| `iChannelResolution[0].xy` | `vec2f(textureDimensions(in0))` |
| `fragColor = c;` | `return c;` |
| Buffer A to D | one `tex.shader` per buffer, wired into the next; a buffer that reads itself goes into a `tex.feedback` loop (below) |

The language:

| GLSL | WGSL |
|---|---|
| `float`, `int`, `vec2`, `vec3`, `vec4`, `ivec2`, `mat2` | `f32`, `i32`, `vec2f`, `vec3f`, `vec4f`, `vec2i`, `mat2x2f` |
| `float x = 1.0;` | `let x = 1.0;` when it never changes, `var x = 1.0;` when it does |
| `#define PI 3.14159`, `const float PI = ...` | `const PI = 3.14159;` |
| `float f(vec2 p) { ... }` | `fn f(p: vec2f) -> f32 { ... }` |
| `for (int i = 0; i < 8; i++)` | `for (var i = 0; i < 8; i++)` |
| `float(i)` | `f32(i)`: an `i32` never turns into an `f32` by itself |
| `c ? a : b` | `select(b, a, c)`: the false value comes first |
| `mod(x, y)` | `x - y * floor(x / y)`. WGSL's `x % y` keeps the sign of `x` and differs below 0 |
| `atan(y, x)` | `atan2(y, x)` |
| `dFdx`, `dFdy` | `dpdx`, `dpdy` |
| `col.rg = vec2(1.0);` | one component at a time (`col.x = 1.0;`), or build the vector anew |
| `out` and `inout` params | return the value, or a struct of several |

The same in both: swizzles that read (`p.xy`, `col.bgr`, `uv.xyx`), `fract`, `floor`, `mix`,
`clamp`, `step`, `smoothstep`, `length`, `normalize`, `dot`, `cross`, `sin`, `cos`, `pow`,
`abs`, `min` and `max`. Numbers and vectors mix as in GLSL: `0.5 + 0.5 * v` works.

## From a snippet to a loop that moves with the music

Three steps, each a few minutes, from a shader to a picture that reacts to sound.

**1. The shader.** Save this as `ring.wgsl` in the project folder. Add a `tex.shader` and set
its `file` to `ring.wgsl`. Select the node: the viewer shows a ring, and the row `energy`
appears under "from the shader".

```wgsl
// A ring in the template's colours, transparent around it.
// @param energy float = 0 0..1 -- how far the ring opens; bind it to the music
@fragment
fn main(v: PnVertex) -> @location(0) vec4f {
    let p = (v.uv - 0.5) * vec2f(pn.resolution.x / pn.resolution.y, 1.0);
    let radius = 0.1 + 0.3 * params.energy;
    let ring = 1.0 - smoothstep(0.0, 0.01, abs(length(p) - radius));
    let col = 0.5 + 0.5 * cos(pn_time.seconds + p.xyx + vec3f(0.0, 2.0, 4.0));
    return vec4f(pow(col, vec3f(2.2)) * ring, ring);
}
```

**2. Feedback.** Each frame builds on the one before, so the ring leaves trails:

- a `tex.constant` (black) into the `initial` input of a `tex.feedback`;
- the feedback into a `tex.transform` with `scale` 1.01 and `rotate` 0.5: the trails drift
  outwards and turn;
- into a `tex.level` with `brightness` 0.95: the trails fade within a second or two;
- into `in0` of a `tex.composite`, the shader into its `in1`;
- the composite back into the feedback's `previous`. That wire is drawn dashed.

The composite is the picture. [tex.feedback](reference/nodes.md#texfeedback) and the `feedback`
example show more of what a loop can do.

**3. Sound.** Add an `audio.device_in` and wire it into a `chan.beat_analysis` (see
[Audio](audio.md)). Wire the analysis into a `chan.filter`, which smooths the jumps. Then bind
`energy`: the link button at the end of its row offers the filter's channels, pick `low`. The
ring now opens with every bass note. Without a microphone, a `chan.lfo` with `offset` 0.5
and `amplitude` 0.5 stands in.

The whole spectrum fits into a shader too: `chan.beat_analysis`'s `spectrum` output into a
`tex.from_chan`, that into `in1`. Then `textureSampleLevel(in1, pn_clamp, vec2f(x, 0.5), 0.0).r`
is the loudness at `x`, low frequencies at 0.

To show it on a wall, wire the composite into an `out.projector`, or through a `tex.mapper`
first ([Mapping without a camera](mapping-without-camera.md)).
