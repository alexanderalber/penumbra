# simulations

Six simulations from penumbra's library in one project: falling sand, growing frost, ripples on
water, reaction-diffusion, slime mould and Lenia. One dropdown chooses which one you see.
[chladni](../chladni/README.md) has its own example, because it needs sound.

## Switching

Look at `/out`.

1. **Pick a simulation** in the dropdown on the node `/simulation`.
2. **Select its node**, for example `/waves`. Its first param, `scene` for sand and waves and
   `preset` for the others, chooses a setup. A setup writes its values into the params below it.
3. **Tune any of them.** "back" beside the first param brings the setup's values back.

**Key 0** starts the simulations over. The ones you do not see start over too. Click into the
editor once so it gets the keys. `/keys` passes the key to the `reset` of all six.

Only the simulation you see runs. The others stand still and cost next to nothing. A simulation
you come back to carries on from where it stopped. If you open one of the others in the editor, its
thumbnails refresh about once a second, and it moves on a little each time.

The dropdown is on the show screen too. To switch by MIDI or OSC, bind `index` of `/show` and `row`
of `/setup` to your channel: 0 is sand, 5 is lenia. Remove the binding of `key` on `/setup` first.

## What each one shows

| simulation | what you see | setups to try |
|---|---|---|
| `/sand` | Grains rain down, pile up on the letters of a word and pour off their edges. | `blob`: sand pours from two moving dots. `drain`: sand vanishes at the bottom. `hourglass`, `pegs` |
| `/growth` | Frost crystals start on the letters, cover the picture, melt where a blob passes and grow back. | `dots`: a crystal at each of seven dots. `coral` around the word, `lightning`, `lichen` |
| `/waves` | Rain falls on a tiled pool. The rings bounce off the letters, and the blob pushes the water. | `beat`: a drop on each beat. `double_slit`, `two_points`, `wake` |
| `/reaction_diffusion` | Two chemicals react and spread as branching coral. The blob wipes a path that grows back. | `letters`: coral only inside the word. `maze`, `mitosis`, `map` |
| `/physarum` | Slime mould: many agents follow a trail and lay one, and the trail becomes a network of glowing veins. The blob draws a vein after it. | `network`: veins link twelve food dots. `word`, `walls`, `foam`, `fire` |
| `/lenia` | Soft creatures glide, swarm, split and die. The blob drops new gliders where it passes. | `home`: three kinds that live only in the word. `word`, `smoothlife`, `trio` |

**A new setup** starts the simulation over. Three of them can carry on instead, with the switch
**`morph`**:

- `/physarum`: `morph` is on. The agents change their ways, and the network reshapes within a
  second or two. Off, a new preset starts over.
- `/reaction_diffusion`: with `morph` on, feed and kill glide to the new preset's values over
  `glide` seconds (6). Maze to solitons and coral to mitosis work well.
- `/lenia`: with `morph` on, the new rules act on the world that is there. Most creatures die or
  turn into the new preset's texture within seconds.

**Starting over by themselves:** `/growth` with `auto_restart` on when the picture is full, and
`/reaction_diffusion` 3 s after its pattern has died.

**Params worth knowing:**

- `/physarum`, `renew`: how many agents die per step and are born again anywhere. `lace` and `walls`
  use 1 in 500, and their mesh stays fine however long it runs. At 0 the mesh thins out within
  a minute, and after a few minutes only a few thick strands are left.
- `/reaction_diffusion`, `outside`: what grows where the word is dark. `dead` keeps the pattern on
  the letters; the other entries put another pattern there. Choose it after the preset, because a
  preset writes its own.

## Putting in your own inputs

The nodes on the left stand in for what an installation feeds in. Wire your node into the
inputs a stand-in goes to, or replace the stand-in.

| stand-in | in an installation | goes to |
|---|---|---|
| `/word` | A scan mask of the object: white on the object, black beside it. Or a word of your own in `text`. | `wall` of sand, `mask` of growth, waves, reaction-diffusion and physarum |
| `/lenia_word` | The same mask as for `/word`. Lenia has a word of its own here, in thick letters, because its creatures need room. | `mask` of lenia |
| `/blob` | The people: `tex.blob_track` on a camera picture, with `show` set to `mask`. People are then white on black. | `heat` of growth, `people` of waves, reaction-diffusion, physarum and lenia |
| `/sand_dots` | Also `tex.blob_track` with `show` set to `mask`: sand pours from the people. | `source` of sand |
| `/sand_drain` | A picture that is white where sand vanishes. | `drain` of sand |
| `/growth_dots` | Bright points in a camera picture, such as LEDs or pins. | `dots` of growth |
| `/metronome` | The beat of the music. It runs at 100 beats a minute here. | `beat` of waves |
| `/physarum_food` | A picture of things to link, bright on black. | `food` of physarum |

What an input does is a param of the simulation. `mask_mode` and `people_mode` set it in physarum
and lenia, `touch` sets it for people in reaction-diffusion, and `use_mask` switches the mask in
waves and reaction-diffusion.

**`/setups`** is a table with a row per simulation: the size and height of the letters in `/word`,
and the size, softness and speed of `/blob`. `/setup` reads the row of the simulation you see. With
your own word and blob in place, you no longer need `/setups` and `/setup`.

**Numbers out.** Each simulation also puts out channels to drive sound or light: `grains` of sand,
`coverage` of growth, `ripple` of waves (0 when still, about 0.04 in scene `pond`), `coverage` and
`activity` of reaction-diffusion and lenia, `coverage` and `alive` of physarum. Reading a
channel of a simulation keeps that simulation running while you see another one.

## Using one in your own project

Add it from the `simulations` tab of the add dialog. The files in `library/` here are copies of
penumbra's library, made the way the add dialog makes them. Edit the copies to change this
project only. [Simulations](../../docs/simulations.md) describes every param, setup and input.
