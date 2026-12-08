# dj-visuals

Three looks that move with a DJ's music. Look at `/out`.

The beat comes from the DJ gear when penumbra hears it on the network: Pioneer and AlphaTheta
players and mixers (Pro DJ Link, see [docs/dj-link.md](../../docs/dj-link.md)). Without DJ gear
it comes from the microphone. The switch happens by itself.

## Trying it

Without DJ gear, start simulated players: `prolink.simulate {players: 2, bpm: 124}` (over the
control channel or the MCP server). `/status` then reads "beat from the DJ gear" and the tempo.
`prolink.simulate {players: 0}` stops them, and the beat comes from the microphone again.

With DJ gear: connect the computer by LAN cable to the mixer's LINK port or the players' switch.
Load a track that rekordbox has analysed and press play. `/dj`'s `devices` output lists what
penumbra hears.

Drag `/look`: 0 is the tunnel, 1 the cloud, 2 the stripes. Between two numbers they crossfade.
`/look` also appears on the show screen. To change looks from a MIDI controller, add a
`chan.midi_in`, then pick **learn from OSC** in the link menu of `value` on `/look` and move a
fader.

## How it is built

**Rhythm.** `/dj` (a `chan.prolink_in`) and `/ear` (a `chan.beat_analysis` on `/mic`) give
the same channels: `beat`, `bar`, `tick`, `bar_beat`, `bpm`. `/rhythm` takes the DJ gear's
channels while `linked` on `/dj` is 1, and the microphone's otherwise. `/smooth` gives
loudness and bass, from the microphone only.

**Beats into numbers.**

- `/ring_flash` and `/flash` turn each beat into a flash that fades, in 0.06 s and 0.2 s.
- `/bar_flash` does the same on the first beat of a bar, in 0.5 s.
- `/punch` and `/bar_punch` add a base brightness for the looks.
- `/hue` swings the colour slowly.

**Looks.**

- `tunnel`: `/ring` is a hexagon that lights up on each beat. `/trail` feeds the picture back
  into itself, a little larger, turned and fainter each frame. Each beat's ring therefore flies
  outward and changes colour.
- `cloud`: smoke from `/cloud` through the palette `magma`. The bass scales it in `/cloud_pump`,
  each beat flashes it.
- `stripes`: bands from `/bands`, tiled six times. They move one tile per bar, and flash on the
  first beat of a bar.

`/screen` is an `out.projector` that is switched off. Tick `active` for a window. Untick
`window` to go fullscreen on a display (`display` picks it).

`/status` shows where the beat comes from and the tempo. It is not part of `/out`. View it on a
second screen during the sound check.

## Without a microphone

`/mic` shows an error and `/cloud_pump` warns that the bass is missing. The beat from the DJ
gear still arrives, and the looks follow it. Set `device` on `/mic` to pick another input
(Helpers > Audio lists them). A line input from the mixer's booth or record output works better
than a microphone in a loud room.

## Try

- `palette` on `/cloud_colour`: `fire`, `ice` or `neon`.
- `sides` on `/ring`: 3 for triangles, 12 for almost circles.
- `scale` on `/tunnel_zoom`: how fast the rings fly. `brightness` on `/tunnel_fade`: how long
  they stay.
- `offset` on `/dj`: milliseconds to move the beat ahead, for a projector that shows the
  picture late.
