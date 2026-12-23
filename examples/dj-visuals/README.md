# dj-visuals

The synthwave show of the example [music-synthwave](../music-synthwave/README.md), live to a DJ's
music. Look at `/out`.

The beat comes from one of three places, the first one that has it:

1. The DJ gear on the network: Pioneer and AlphaTheta players and mixers (Pro DJ Link, see
   [docs/dj-link.md](../../docs/dj-link.md)).
2. A MIDI clock: from DJ software that sends one, or from a mixer with a MIDI output.
3. The microphone.

The switch happens by itself.

## Trying it

Without DJ gear, start simulated players: `prolink.simulate {players: 2, bpm: 124}` (over the
control channel or the MCP server). `/status` then reads "beat from the DJ gear" and the tempo.
`prolink.simulate {players: 0}` stops them, and the beat comes from the microphone again.

With a MIDI clock: plug the MIDI interface or the mixer's USB cable into this computer, and turn
on the clock output of the software or mixer. `/status` reads "beat from the MIDI clock" while
clocks arrive and the clock is not stopped. `midi.status` lists the MIDI inputs penumbra sees.
On the computer that also runs the DJ software, a virtual MIDI cable such as loopMIDI carries
the clock from one program to the other.

With DJ gear: connect the computer by LAN cable to the mixer's LINK port or the players' switch.
Load a track that rekordbox has analysed and press play. `/dj`'s `devices` output lists what
penumbra hears.

`/screen` is an `out.projector` that is switched off. Tick `active` for a window. Untick
`window` to go fullscreen on a display (`display` picks it).

## How it is built

**Rhythm.** `/dj` (a `chan.prolink_in`), `/midi` (a `chan.midi_in`) and `/ear` (a
`chan.beat_analysis` on `/mic`) give the same channels: `beat`, `bar`, `tick`, `bar_beat`, `bpm`.
`/rhythm` takes the DJ gear's channels while `linked` on `/dj` is 1. Otherwise it takes the MIDI
clock's while `playing` on `/midi` is 1, and the microphone's when neither is.

**The show.** `/synthwave` holds the whole network of music-synthwave, without its song: two
stages and 15 elements, copied under `library/`. Every 16 bars one row of the arrangement table
gives way to the next, with a fade over a bar or two. The rows are those the song had, without
intro, break and outro: 8 rows on the synthwave world, then 9 in the tunnel. After the last row
the first comes again, about every 9 minutes at 124 BPM. The changes follow the bars counted from
the start, not the drops of the tracks.

`/synthwave/bus` stands in for the song's `chan.beat_grid` and gives the elements its channels:

- `travelled` adds up the tempo, so the world moves one grid cell per beat. It moves on evenly
  when the DJ changes the master deck. After 64 rounds of the table, about 9 hours, it starts again
  at 0, and the world jumps once. Without that the motion would stutter from the second day on.
- `beat` and `bar` come from `/rhythm`. `beat_index` and `bar_index` count from the start.
- `seconds` is `travelled` as seconds of the song at 120 BPM, in a loop. It plays the table.
- `build` rises over the 8 bars before each change, and the light lifts as in the song.
- `energy_low`, `energy_mid`, `energy_high`, `onset` and `kick` come from the microphone. They are 0
  while there is none.
- `drop` stays 0 and `section_role` says "main" all the time.

**Status.** `/status` shows where the beat comes from and the tempo. It is not part of `/out`.
View it on a second screen during the sound check.

**Cost.** About 5 ms per frame at 1920 x 1080 on an RTX 3090, and about 1.2 GB of GPU memory
(measured for music-synthwave). The shaders compile on the first open, which takes a while.

## Without MIDI

`/midi` shows an error when the computer has no MIDI input. Nothing else changes. `/midi` listens
to every MIDI input. If it takes a controller the DJ software needs, set `device` on `/midi` to
part of the clock source's name.

## Without a microphone

`/mic` shows an error. The beat from the DJ gear still arrives, and the show follows it, but
the sky does not brighten with the bass and the equalisers in the tunnel stay flat. Set
`device` on `/mic` to pick another input (Helpers > Audio lists them). A line input from the
mixer's booth or record output works better than a microphone in a loud room.

## Try

- `/synthwave/arrangement/table`: a cell per element and row. `1` shows the element in that row.
- `offset` on `/dj`: milliseconds to move the beat ahead, for a projector that shows the
  picture late.

**Swap an element.** This puts `floor_pillars` from the [library](../../library/README.md#a-stage-for-music)
in the place of the palms. It shows in the rows the palms had:

1. `comp.load {file: "floor_pillars", path: "/synthwave/floor_slot/pillars"}` copies it into
   `library/`.
2. Wire it: `node.connect {from: "/synthwave/floor_slot/grid_beats_in", to: "/synthwave/floor_slot/pillars", input: "bus"}`
   and the same from `lane_in` to its `lane`.
3. `node.connect {from: "/synthwave/floor_slot/pillars", output: "out", to: "/synthwave/floor_slot/floor", input: "in2"}`
   takes the input of `palms`.
4. `node.bind {param: "/synthwave/floor_slot/pillars.presence", from: "/synthwave/arrangement/table_mix", channel: "palms"}`
   lets the `palms` column of the table show and hide it.
5. `node.delete {path: "/synthwave/floor_slot/palms"}`.

An element with a `warmth` param follows the show's colours when you bind that to the `warmth`
channel of `table_mix`. The recipe in the music-synthwave README writes the table afresh from the
song. There is no song here, so it does not work in this project.
