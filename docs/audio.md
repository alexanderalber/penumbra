# Audio

To make visuals respond to sound, connect a microphone or audio interface through
`audio.device_in`, or play a file with `audio.file`. Choose an analysis node below and
bind one of its output channels to a parameter. For example, you can make an image
brighter as the music gets louder.

- `chan.audio_envelope` measures [loudness](#loudness) separately for each input channel.
- `chan.audio_spectrum` gives the [spectrum](#spectrum) as a set of numbers and a texture.
- `chan.audio_pitch` estimates the [pitch](#pitch) of a voice, whistle or instrument.
- `chan.audio_waveform` gives the samples themselves, to draw an
  [oscilloscope line](#waveform).
- `chan.beat_analysis` tracks [beats, bars and tempo](#tempo-and-beat) live and reports
  levels and hits.
- `chan.beat_grid` analyses the [beats, bars, levels and hits of a file](#beats-of-a-sound-file)
  in advance. Connect it to `audio.file`.
- `chan.tap_tempo` gives beats and bars at a [tempo you tap](#tempo-by-hand), without any sound.

To track the energy in a single frequency band, set `audio.filter` to `bandpass` and
connect its output to `chan.audio_envelope`.

## Sound is its own family

A cyan `audio` wire carries a continuous stream of samples in blocks. Each block starts
where the last one ended. A parameter bound to a `chan` wire uses the latest value of
a channel. To control a parameter with audio, first convert the stream to channels
with one of the analysis nodes above. You can't connect an `audio` output directly to
a `chan` input.

- `audio.device_in` reads a microphone or an audio interface.
- `audio.oscillator` makes a test tone. `shape` is sine, saw, square, triangle or noise. The
  params `frequency` and `amplitude` can be bound; a change glides across one frame, so it
  does not click. `rate` is the sample rate, 48000 by default.
- `audio.mix` adds up to eight sounds. Each input has its own gain (`gain0` to `gain7`), and
  `gain` sets the whole. Inputs may have different sample rates. See
  [Mixing rates and devices](#mixing-rates-and-devices).
- `audio.file` plays a sound file (WAV, FLAC, MP3, Ogg Vorbis, or the AAC sound of an MP4, MOV
  or M4A), looped or once, at `rate` whatever the file's rate. See
  [Playing sound files](#playing-sound-files).
- `audio.filter` shapes a sound by frequency. See [Filter](#filter).
- `audio.compressor` turns a sound down while it, or a second sound, is loud. See
  [Compressor](#compressor).
- `audio.instrument` and `audio.ambience` are ready-made sounds in a key and scale, played by
  channels. See [Instruments and ambience](#instruments-and-ambience).
- `chan.read` reads an audio node too: the rate, the block's length, `peak` and `rms` per
  channel, and with `samples: true` the whole block.

The viewer shows sound as the last 50 ms of its waveform and a peak meter per channel in
dBFS. The waveform starts at a rising zero crossing, so a steady tone stands still.

At 60 fps a tone generator produces 800 samples per frame at 48 kHz and 735 at 44.1 kHz.
When the sample rate doesn't divide evenly by the frame rate, the block length varies
to keep the audio in sync. Each block spans the interval between consecutive frame
times rounded to the nearest sample. If the show skips frames, the next block includes
the missing samples for gaps of up to half a second. After a longer gap or a jump
backwards, the generator starts a new block at the current position.

## Mixing rates and devices

**Rate.** By default, `audio.mix` uses the sample rate of the first connected input.
To choose another, set `rate` under "more", for example to 48000. The mixer resamples
other inputs to match. Its frequency response stays flat within 0.01 dB up to 20 kHz.
Conversion artefacts are more than 90 dB below the signal.

**Timing.** The mixer produces a block whenever the first connected input supplies one.
Connect the source with the most critical timing to `in0`, usually a generator or
instrument.

**Delay.** Sources running on the show clock at the mixer's rate mix sample for sample
with no added delay. Resampling adds about 2 ms. Microphones and interfaces connected via
`audio.device_in` deliver blocks at irregular intervals on their own clock. Buffering
adds about 12 to 16 ms, roughly one device buffer, and compensates for small differences
in clock speed.

**Gaps.** If the mixer runs short of samples from a device, it fades that input out and
back in. If too many samples arrive at once, it drops the oldest ones with a short
crossfade. The node reports counts in a warning.

## Playing sound

Connect a source to `out.audio` to hear it on speakers or headphones. Mono plays through
all speakers and stereo uses the left and right channels. Choose an output from the
`...` menu next to `device`, enter part of its name or leave it empty to use the system
default. `level` sets the volume in dB and `mute` silences this node. Both changes
take effect gradually over one frame.

**Room.** By default, `out.audio` adds a little reverb to simulate a small room.
Set `reverb` to 0 if the room already has enough reverberation or another effect
adds it.

- `reverb` controls the balance between direct and reflected sound. At 0 you hear only
  direct sound. At 0.2 (default) the reverb is about 11 dB quieter than the direct
  sound. At 1 you hear only the reverb.
- `room` sets the decay time. At 0 the decay takes 0.3 s, at 0.4 (default) it takes
  0.85 s, at 0.7 it takes 1.8 s and at 1 it takes 4 s.
- `damping` under "more" makes high frequencies decay faster for a warmer sound.

Reverb adds stereo width to a mono source. A mono speaker plays the average of both
channels. Muting or pausing silences the reverb tail. Seeking clears it.

**Limiter.** Each output has a permanent limiter at -1 dBFS. If the node warns that
the limiter is reducing the level, lower `level` until the warning disappears.
Multiple `out.audio` nodes on one device must use the same sample rate. Their combined
output also passes through a limiter. To play sources at different rates on one
device, connect them to `audio.mix` first.

Sound plays while the show runs. Pause the show and the output fades out; play it and the sound
comes back. This holds for a microphone routed to `out.audio` too. `audio.mute` mutes every
output at once: a panic button, also in Helpers > Audio.

The delay from a frame to the speaker has two parts. `latency` is what penumbra queues, 50 ms
by default. The device adds its own buffer, about 30 to 50 ms in Windows' shared mode. A smaller
`latency` answers faster. 30 ms holds on a calm machine, but then a late frame is heard as a
gap. `audio.status` shows the delay and counts the gaps. `audio.measure_latency` plays quiet
clicks and finds them again on an input. The input `loopback:Speakers` records what the output
named Speakers plays, without a cable.

**Recording.** `out.video` records the sound with the picture, each frame of sound at its show
time. The sound is the chain wired to its `audio` input, or else the sum of every `out.audio`
as the speakers get it. This holds for a render slower than real time too, where nothing plays
on the speakers. See [Recording](recording.md#sound).
`out.audio_file` records sound alone, see below.

## Recording sound to a file

`out.audio_file` records sound to a WAV file. Turn `record` on, or press its record button, to
start a new file. Turn it off to finish the file. `audio_file_out.start` and `.stop` do the same
by command. A binding to a channel starts and stops it from OSC or a button. A project always
opens with `record` off.

`source` says what is recorded. With `input` (the default), it is the sound wired to `in`: its
rate, and its channels up to 64. With `all`, it is what every `out.audio` plays, added up as
the speakers get it, in stereo. `audio.mute` silences the room; the file keeps the sound.

`format` `pcm24` stores 24-bit integers, which every editing program opens. Sound above full
scale is clipped. `float32` keeps it, in files a third larger.

The file goes to `file`, relative to the project. Left empty, it goes to
`recordings/<node name>.wav`. An existing file is never overwritten: the recording takes the
next free name with `_2`, `_3`, ... The file appears with the first sound. A recording that got
no sound writes no file.

Each sample goes where its show time falls. A pause records nothing. A jump back, or more than
a second ahead, continues the file without a gap. A shorter jump ahead leaves silence for the
time skipped. When the input changes its rate or channel count, the new sound is left out and
the node warns. Turn `record` off and on for a file in the new format.

The file stays readable while it records: its header is brought up to date every second. A
crash loses at most the last second. A WAV file holds at most 4 GB, about 4 hours of stereo at
48 kHz in `pcm24`. A recording that reaches it goes on in the next numbered file, and no sample
is lost in between. `audio_file_out.status` shows the file, its length and what was dropped or
left out. The earlier files are listed under `parts`.

After an error, such as a network drive that fails for a moment, the recording also goes on in
a new file. The waits and limits are those of `out.video` (see
[Recording](recording.md#recording)).

When the disk fills up, the recording stops by itself at about 270 MB free, and its file stays
whole. The node warns before that, as `out.video` does (see [Recording](recording.md#recording)).

## Playing sound files

`audio.file` plays a recorded sound: music, an atmosphere, a sample. Wire its `out` into an
`out.audio` to hear it.

Its playhead moves as a `tex.video_file`'s does. Playback begins at `start` and follows the
show clock, times `speed`. So a video and its sound stay together when both nodes get the same
file, `start` and `speed`. A node that nothing reads holds its place. After a pause of more
than half a second it goes on where it was.

`speed` works as on tape. At 2 the file plays twice as fast and an octave higher; at 0.5, half
as fast and an octave lower. `play` off fades the sound out and holds the place.

`wait_for_grid` on: the file starts when the beat analysis of a `chan.beat_grid` on it ends. The first
open of a new file stays silent for those seconds, and the show plays in step from the file's start.
A file analysed before plays at once.

A restart plays the file again from `start`. You restart with the play button in the panel,
with `audio.play {path}`, or by turning `restart` on (bind a channel to cue it). With `loop`
off, a restart plays the file once, as a one-shot sample. `restart_on_show` restarts whenever
a switch or sequence picks the sound again.

**After a crash in show mode** the file plays on from where it was, to the second, instead of
from `start`. A show that follows the music comes back with it. With `position` bound, the
channel says where the file is.

**Jumps.** A change of `start` jumps there at once, and so does `position` set by hand. The
command `audio.seek {path, seconds}` does the same without an edit. The old sound fades out and
the new place fades in, over 4 ms each. A looping file stays in its pass, so `loops` keeps
counting.

**Scrubbing.** Bind a channel to `position`, and the channel says where the file is, in
seconds. `play`, `speed` and restarts are ignored while it is bound. The sound follows like a
tape moved by hand. Moving at real time, the file plays as it is; backwards, it plays
reversed; faster or slower, the pitch follows. A position that stands still is silent. A
position that moves faster than 4 times real time is silent too, so a slider thrown across the
file makes no noise and no clicks. The sound comes back, faded in, once it moves slower again.
Bind the same channel to the `position` of a `tex.video_file` with the same file, and picture
and sound scrub together. A `chan.beat_grid` on the file follows the position: its beat is the
one at the position, and it ticks only while the position moves forward across a beat. Unbind
`position`, and the file plays on from where it stands.

Short files (up to about 87 s of 48 kHz stereo) are decoded into memory, so loops, restarts,
jumps and scrubbing are instant. Longer files are decoded a few seconds ahead while they play.
Scrubbed backwards, a longer file is decoded a few seconds behind instead. A jump far into a
long file can leave a moment of silence; the node counts these gaps and warns. A file that is
missing or cannot be read plays silence and warns. If a USB stick or network drive drops out while
a file plays, the node warns and keeps trying to read on. The sound goes on once the drive is
back. A place that stays unreadable for about 20 seconds although the file opens counts as the end
of the file. Ogg files with FLAC or Opus sound, and ALAC,
MP1 or MP2 sound, are not played: convert them to FLAC or MP3.

The sound comes out at `rate` (48000 by default), with as many channels as the file has.
`channels` makes it mono or stereo. `audio.file_info {path}` tells the file's codec, rate,
channels and length and where the playhead is.

## Filter

`audio.filter` filters any sound, every channel on its own, at any sample rate. Wire a sound
into `in`; the output has the same channels and rate.

**Types.** `lowpass` removes the highs above `cutoff`, `highpass` the lows below it.
`bandpass` keeps only a band around `cutoff`, `notch` cuts a narrow band out, e.g. a hum.
`peak` turns a band around `cutoff` up or down by `gain` (dB). `low_shelf` turns everything
below `cutoff` up or down by `gain`, e.g. to tame a room's boom. `high_shelf` does the same
above `cutoff`.

**Resonance.** `resonance` 0.2 is a plain filter without a bump (Q 0.7). Higher adds a ringing
peak at `cutoff` for lowpass and highpass, and narrows the band of bandpass, notch and peak.
At 1 (Q 20) a lowpass nearly whistles. `slope` 24 removes twice as much per octave as 12, for
lowpass and highpass.

**Moving it.** `cutoff`, `resonance`, `gain` and even `type` glide to a new value in about
15 ms. Bind `cutoff` to tracking or an lfo: a sweep never clicks or zippers. `mix` (under
more) blends the filtered sound with the input.

## Compressor

`audio.compressor` turns a sound down while it is loud. Two common uses:

**The music dips at every kick.** Wire the music into `in` and the kick into `sidechain`. The kick
steers and is not heard in the output, so add it back with an `audio.mix`. Start with `threshold`
-24, `ratio` 4, `attack` 0.005 and `release` 0.2. The music drops at each kick and swells back
before the next one. A lower `threshold` makes the dip deeper, a longer `release` the swell slower.
With a voice on `sidechain` the music makes room while someone speaks: `release` 0.8 keeps it from
jumping up between words.

**A voice or a mix gets even.** Leave `sidechain` empty: the sound steers itself. Start with
`threshold` -24, `ratio` 3, `attack` 0.01 and `release` 0.2. Loud words come down. Then raise `gain`
until the whole is as loud as before: quiet words now stand out more, and so does the room's noise.

**Threshold and ratio.** Peaks above `threshold` turn the sound down. At `ratio` 4 a peak 12 dB
above it comes out 3 dB above it. The peak meters in the viewer show how loud a sound is: put
`threshold` 6 to 12 dB below its loud peaks.

**A light that dips too.** The output `reduction` carries how far the sound is turned down now. Bind a
brightness to its channel `factor`: 1 is untouched, 0.5 half. The channel `reduction` is the same in
dB. Watch it while you set `threshold`: 3 to 6 dB is gentle, 12 dB is a clear dip.

All channels are turned down by the same amount, so left and right stay in balance. The sidechain
may have another sample rate and other channels. It then arrives a little later, as in
[Mixing rates and devices](#mixing-rates-and-devices).

## Instruments and ambience

Two nodes make music from channels, with no sound design needed. Both play in a `key` and
`scale`, so any notes together sound fine. The default is C major pentatonic.

**`audio.instrument`** plays one-shot sounds that fade by themselves: `pluck`, `mallet`,
`bell`, `kick` and `hat`. Wire channels into `play`. Each channel is
a lane that starts a note when its value crosses `threshold` (0). `trigger` picks the
direction: `up` for pulses such as an onset or a key, `both` for a swinging value, which plays
at every pass. The note starts at the exact sample of the crossing, interpolated between
frames. A tracked position or an lfo lands within a fraction of a millisecond. A pulse that
only knows its frame starts at the frame's first sample. `decay` sets how long a note rings,
`brightness` how sharp it sounds. `voices` (32) limits the notes at once; one more fades out
the oldest in 5 ms. To try a sound without wiring anything, press `play` in the params, or run
`audio.play {path, lane?}`. One note plays at the next frame, as lane 0 (or `lane`) would. The
note is heard only through an `out.audio` while the show plays. A press while paused is
dropped.

**`audio.ambience`** holds a sound without notes: `drone`, `pad`, `noise` (like wind),
`water` (a stream) or `rain`. Pitch, `brightness`, `swarm`, `density` and `level` follow their
params smoothly over `glide` (0.1 s), so bind them to tracking. Nothing wired: one tone sounds all the time. With
channels wired into `gate`, each channel holds its own tone while its value is above
`threshold`. The tone fades in over `attack` and out over `release`.

**Water.** `water` sounds like running water: a low rumble, a gurgle between 200 and 600 Hz, a
splash around 4 kHz and a hiss above 6 kHz. Each band swells and fades on its own, at random,
from a fifth of a second to a few seconds. Small bubbles pop in the gurgle. `brightness` 0 is
a deep river, 1 a bright trickle with more bubbles.

**Rain.** `rain` is a soft rush with droplets ticking in it. `density` sets how hard it rains:
0 is a drizzle of 3 drops a second over a faint rush, 0.5 about 90 drops a second, 1 a
downpour of 600 over a loud rush. `brightness` 0 sounds distant and dull, 1 close and crisp.
`density` does nothing with the other presets.

**Swarm.** `swarm` works with `drone` and `pad`. At 0 every tone sits on its note. Above 0 each
tone becomes eight voices whose pitches wander slowly at random around the note. 0.2 sounds
like a chorus. At 1 the voices roam up to half an octave either side, and the chord dissolves
into a moving cloud. Turn `swarm` back to 0 and every voice glides onto its note. Bind `swarm`
to movement: people moving make a cloud, and the chord comes back when they stand still. The
loudness stays about the same across `swarm`.

**Pitch.** `note` 0 plays the root in `octave` (4 holds middle C; A4 is 440 Hz), `note` 1
plays `range` octaves higher (2). `note` is rounded to the nearest note of the scale. Lane `i`
adds `i * spread` notes of the scale: with key F, octave 3 and spread 1, ten lanes play F3 G3
A3 C4 D4 F4 G4 A4 C5 D5. Scale `off` gives free pitch for a theremin. `kick`, `hat`,
`noise`, `water` and `rain` ignore pitch.

**Level.** `level` is -12 dB by default. One note then peaks around -13 to -16 dBFS. A pile of
notes bends softly below full scale instead of clipping. Every note has velocity 1.

## Loudness

`chan.audio_envelope` gives one channel per sound channel, with the same names (`ch1`,
`ch2`, ...). Its value is how loud that channel is now.

**Detect.** `rms` (the default) averages the power: loudness as heard. A sine at -20 dBFS reads
-23 dB. `peak` follows the waveform's crests, as a peak meter: the same sine reads -20 dB.

**Attack and release.** `attack` (0.01 s) is how fast the value rises when the sound gets
louder: about two thirds of the way in that time. `release` (0.2 s) is how slowly it falls: to
about a third in that time. A long release holds each hit long enough for the eye.

**Unit.** `linear` (the default) is the amplitude: 1 is full scale, -20 dBFS is 0.1. `db` is
dBFS. `level` maps `floor` to 0 and full scale to 1, ready to drive a param. Quieter than
`floor` (-60 dB) counts as silence: 0 in `linear` and `level`, the floor itself in `db`. There
is no normalising: a quiet microphone reads quiet. `chan.math` scales the value.

Every sample counts, at any sample rate. A device that delivered nothing for a frame does not
count its last block twice.

## Spectrum

`chan.audio_spectrum` measures how loud each frequency band is now. `bands` (32, from 4 to
512) run from `min` (30 Hz) to `max` (16 kHz). With `spacing` `log` (the default) each band is
the same share of an octave, as the ear hears; `linear` gives each the same width in Hz. A
`max` above half the sample rate ends there, with a warning. `channel` picks one channel;
empty mixes all.

**Values.** `unit` is `level` by default: 0 at `floor` (-60 dB), 1 at full scale. `linear` and
`db` are as for the envelope: a sine at -20 dBFS reads 0.1 or -20 dB in its band. A band rises
over `attack` (0 s, at once) and falls over `release` (0.2 s).

**Outputs.** `out` is one channel, `spectrum`, whose samples are the bands, low to high. The
viewer draws it as a curve over the band number. `texture` is the same numbers as a picture,
`bands` pixels wide, in grey. `history` (1) sets its rows. With more rows, row 0 at the top is
now, and every new block of sound moves the older rows down by one: a scrolling spectrogram. In
a shader, `uv.x` is the frequency band and `uv.y` how long ago. The texture is made only while
something reads it; its rows start empty when it is read again.

**Resolution.** Each frame looks at the newest 11 to 85 ms of sound (512 to 4096 samples at
48 kHz): more for narrow bands, less for wide ones. Bands below about 200 Hz are narrower than
that resolution with 32 log bands. A tone there spreads into its neighbours, and with many
bands neighbouring low bands repeat one value.

## Waveform

`chan.audio_waveform` gives the newest `length` samples of a sound (1024, or 21 ms at 48 kHz) as
channel samples, from -1 to 1 at full scale.

**An oscilloscope line.** Set `layout` to `line`. Wire it into `pts.from_chan`, then `geo.from_pts`
with `mode` `lines`, then `tex.render`. Its `view.camera` looks from `[0, -3, 0]`. The line is 2 m
wide and stands upright. To draw a quiet sound higher, put a `geo.transform` before the render and
raise the third number of its `scale`. The `width` of `geo.from_pts` sets how thick the line is.

**A figure.** `layout` `figure` moves the line across with the first sound channel and up with the
second. It needs a sound with two channels: a stereo file or a device with two inputs. Stereo music
draws a cloud: a slanted line where both sides are the same, wider the more they differ. A file with
200 Hz on the left and 300 Hz on the right draws a Lissajous figure.

**A picture.** Leave `layout` at `channels` and wire it into `tex.from_chan` with `low` -1. The
picture has one row per sound channel and a pixel per sample.

**Standing still.** With `steady` on, the picture starts where the wave rises through 0, so a steady
tone stands still. Below about 20 Hz, and in a sound without such a point, it shows the newest
samples. When a device delivers nothing, the last picture stays.

The channels keep the sound's sample rate. A param bound to them reads only the newest sample shown,
which jumps from frame to frame. For the loudness bind `chan.audio_envelope`.

## Pitch

`chan.audio_pitch` finds which tone is sounding: the note of a voice, a whistle or an
instrument, or the strongest tone of a mix. Its `note` holds the last sure tone through pauses,
so a picture keeps its state between two phrases.

| channel | what |
|---|---|
| `note` | the last sure tone as a MIDI note number with fraction: 60 is middle C, 69 is the A at 440 Hz, 12 more is an octave up. Held through silence and noise. 0 until the first tone |
| `frequency` | `note` in Hz |
| `pitch_class` | `note` within its octave, 0 (C) to 12. Every C reads the same, ready for a hue |
| `clarity` | 0 to 1: how clearly the sound repeats at its pitch now. A clean sung or whistled tone reads above 0.9, white noise below 0.3, rumble and a dense mix mostly below 0.8 |
| `sure` | 1 while `note` follows the sound |
| `heard_note`, `heard_frequency` | the estimate now, sure or not. 0 in silence |

**Sure.** A tone counts once its `clarity` reaches `threshold` (0.8) in three estimates in a
row, 10 ms apart, each within a semitone of the one before. Then `note` moves to it. `smooth`
(0.05 s) is how long `note` takes to get about two thirds of the way; 0 jumps. Quieter than
`floor` (-60 dB) is silence.

**Range.** `min` (50 Hz) and `max` (4000 Hz) set where to look. Try 80 to 1000 Hz for a voice
and 400 to 4000 Hz for whistling. Sound above `max` is filtered down first, so 40 to 200 Hz
follows a bass line under a louder melody. A tone above `max` reads `clarity` 0 and leaves
`note` alone. A tone below `min` may read an octave higher.

**Latency.** A new tone is sure 30 to 60 ms after it starts, plus the frame. The analysis
looks at two periods of `min`, 40 ms at 50 Hz, so a higher `min` answers sooner. Tracking costs
about 1 % of one CPU core at the default range, and runs only while something reads the node.

**Chords and music.** Two notes a fifth apart read an octave below the lower one: together they
repeat at that pitch. A major third reads two octaves below the lower note, two notes a
semitone apart read between them. In a full mix `clarity` stays mostly low, and `note` moves
only where one tone stands out, often the bass.

**A tone picks a value.**

1. Wire `audio.device_in` into a `chan.audio_pitch`. Set `channel` to the microphone's input.
2. Wire `out` into a `chan.math` with `op` `subtract` and `b` 48. The result is 0 at C3 and
   counts semitones up from there: 12 at C4, 24 at C5.
3. Bind the param to the `chan.math`'s `note`. A param that takes whole numbers picks one
   value per semitone; a float glides between them. A `chan.math` `multiply` after it spreads
   more or fewer values over an octave.
4. For a colour per note, bind a hue to `pitch_class` through a `chan.math` `divide` by 12.
5. For a flash each time a tone starts after a pause, wire `out` into a `chan.select` with
   `channels` `sure`, then into a `chan.envelope` in `trigger` mode.

## Setting up

1. Add `audio.device_in` (Tab > audio > device_in). Leave `device` empty to use the
   system default. Its name appears in grey. To choose another device, use the `...`
   menu or type part of a name such as `Focusrite`. Hover over the field or run
   `audio.status` to check which device matched. The device opens in shared mode so
   other applications can use it too.
2. Check the level meters in the [Helpers window](helpers.md#audio). Connect
   `audio.device_in` to `chan.beat_analysis`.
3. [Bind a parameter](concepts.md#bindings) to one of the analysis channels. Drag a wire
   from the output to the parameter row or choose a channel from the parameter's link menu.

`audio.device_in` outputs all samples received since its last update at the device's sample
rate. Each device channel has its own output channel (`ch1`, `ch2`, and so on). Capture
continues while the show is paused. If the device disconnects, the node displays an error
and tries to reopen it every two seconds.

Projects saved before `audio` was a family name the node `chan.audio_in`. They open with
the new name. A wire from it, or from an NDI source's sound, into a chan node other than the
analysis is left out on opening, and so is a binding to it; the log names each. Put a
`chan.beat_analysis` in between and bind to the analysis.

## What the analysis gives

All values are channels of the `out` output, in this order:

| channel | what |
|---|---|
| `level` | loudness, 0 to 1 |
| `low`, `mid`, `high` | loudness of the bands below 150 Hz, between, above 2.5 kHz (params `low`, `high`) |
| `onset` | 1 in the frame a sound starts (a hit, a note), else 0 |
| `kick` | 1 in the frame a sound starts in the low band. A low band quieter than `floor` gives none |
| `beat` | 0 at each beat, rising to 1 at the next: drive anything that should move with the beat. Keeps running at the last tempo while not `locked` |
| `tick` | 1 in the frame a beat starts, only while `locked` or `coasting` |
| `bar` | 0 at each bar's first beat, rising to 1 at the next bar |
| `bar_beat` | the beat within the bar: 0, 1, 2, 3 |
| `bpm` | the tempo, 0 until a beat has locked once |
| `confidence` | 0 to 1: how much more clearly the sound repeats at that tempo than at the other tempos in range. Noise and speech stay below 0.15; music with a clear beat reads 0.4 to 0.8 |
| `rms`, `peak` | the raw level, full scale is 1 |
| `beats_per_bar`, `low_hz`, `high_hz` | the params `beats_per_bar`, `low` and `high` as they are (bound ones evaluated), for what draws the analysis |
| `locked` | 1 while a beat is heard: the tempo has held with a `confidence` of at least 0.2 for about 2 seconds. 0 on noise, speech and silence. Multiply what pulses with `beat` by `locked` to stop it there |
| `coasting` | 1 when the lock was lost but the sound still has onsets at the tempo: `tick` goes on from the running beat for up to 30 seconds. Never 1 while `locked`. Gate with `locked` alone to stop at once, with `locked` plus `coasting` to ride through a weak passage |

With `normalize` on (the default), a quiet microphone still spans 0 to 1. `level`, the bands
and the spectrum are measured against their range over the last 4 seconds. A single knock
does not squash them: it is too short to set the top of that range. Sound below `floor`
(-60 dB) counts as silence: the values read 0, no onsets or beats are found in it, and the range stays as it was. If a silent room
does not read 0, raise `floor` above the room's noise. A constant offset that the
interface adds is taken off by itself within about 2 seconds of a quiet room. If quiet sound reads 0, lift it with
`trim` (up to 24 dB), which changes the analysis only.

`level` covers 20 Hz to 16 kHz, the three bands together. `rms` and `peak` are the whole signal
as it comes in, including noise above the hearing range that some interfaces add at 96 kHz.
A microphone on one input of a stereo interface arrives 6 dB quieter when both channels are
averaged: set `channel` to its input.

The second output, `spectrum`, is one channel whose samples are the loudness of `bands` (32)
bands from 30 Hz to 16 kHz, low to high, each 0 to 1 over 60 dB.

## The meters in the viewer

Selected, the analysis shows meters in the viewer, made to be read at a glance during a show:

- **Level and bands:** `level`, `low`, `mid` and `high` as bars (in the colours their curves
  have in the plot), each with a white line that holds its peak for a second, then falls.
- **Tempo:** `bpm` in large type, `--` until a tempo is found. The less sure the analysis is,
  the dimmer the number; the bar below it is `confidence` (red below 0.2, amber, green from 0.4). Without a beat
  the caption says "no beat".
- **Beat light:** a disc that flashes on each beat, amber on a bar's first, blue on the others,
  in a ring that fills with `beat` from one beat to the next. It flashes only while `locked`
  or `coasting`; the ring dims while no beat is locked. While coasting the caption says
  "coasting".
- **Bar:** a cell per beat of the bar (the `beats_per_bar` channel), the first outlined in amber; the
  current one (`bar_beat`) is lit and fills with `beat`. The line below fills with `bar`.
- **Hits:** the last four seconds of kicks, onsets and beats as marks moving left, a row each
  (a bar's first beat amber); the dot before each row flashes on its hit.
- **Spectrum:** the `spectrum` output as bars, low to high, coloured as the low, mid and high
  bands (by the `low_hz` and `high_hz` channels).

In a narrow column the spectrum and the rows' names are left out. The icon with the level bars
at the right of the viewer's title row switches to the plot of the channels and back
(`ui.options {audio_view: "meters" | "plot"}`); the choice is kept with the project and holds for every analysis. The
meters keep their short memory (peaks, recent hits) in the viewer: switching nodes starts it
over.

## The meters as a picture

The analysis' third output, `meters`, is the same meters as a texture, to project during a
sound check, put on a monitor output or lay over the show: wire it into a tex node, or pick it
in the dropdown of outputs in the viewer's title row (`ui.view {path, output: "meters"}`). `width` and `height` in the
analysis' `meters` section (1920 x 1080; `keep_size` pins them against `res.optimize`) set the
picture's size; it is laid out as the viewer would draw it at about 640 x 360 and enlarged, so
type and lines keep their proportions at any size, and below about 150 pixels of height the
spectrum and the rows' names go, as in a narrow viewer.

Around the meters the texture is transparent, ready for a `tex.composite` over the show. For a
solid picture, composite it over a `tex.constant` of the colour wanted. The viewer shows this
output on black, as its meters view.

The output is drawn only while something reads it: a wire into a node that cooks (for an
output, the viewer or a thumbnail), the viewer showing it, or `node.snapshot`. Otherwise the
analysis does not draw, and holds no textures for it. While drawn it costs about a quarter of a
millisecond at 1080p and keeps its own short memory (peaks, recent hits) on a steady clock, as
the viewer does; `node.reset` (or R) on the analysis clears it, and it starts over when the
output is read again after a pause. It is drawn when the analysis cooks, that is when audio
arrives, also while the show is paused. The text is set in Inter; a size seen for the first
time shows its characters a frame or two later.

## Tempo and beat

The tempo is found after about four seconds of music and follows a new track within a few
seconds. It is looked for between `min_bpm` (70) and `max_bpm` (180); keep the two less than
an octave apart, so half or double the tempo is not taken. With `min_bpm` below about 30 the
first beat takes 10 seconds or more to find, since four beats of the slowest tempo have to pass.

The beat locks (`locked` reads 1) after about 2 seconds of a clear beat, so 4 to 6 seconds
after the music starts. It lets go about 4 seconds after the music stops or falls below
`floor`. When speech follows the music, letting go takes about 9 seconds: the tempo is measured
over the last 8 seconds, and the music has to leave them first. While no beat is locked, `tick`
stays 0 and the beat light stays dark. `beat` and `bar` keep running at the last tempo, so
visuals stay in time through a breakdown. Gate them with `locked` where they should stop.

A breakdown or a loud room can drop the lock while the beat goes on. Then the beat
**coasts**: `coasting` reads 1 and `tick` keeps coming from the running beat. It needs onsets
in the last second and a half that still repeat at the tempo, with a `confidence` of 0.1 or
more. It ends when they stop, and at the latest 30 seconds after the beat last counted as
clear. Noise alone, speech and silence do not coast.

The beat follows small drifts within a second or two. A jump of the beat by a quarter or half
of a beat, as at a hard cut in a DJ mix, takes about 9 seconds to follow. A short stretch of
off-beat hits (a fill, a syncopated break) therefore leaves the beat where it was.

In a loud room, with crowd noise or a fan near the microphone, turn on `superflux` (in the
`more` section). The onsets then ignore the slow wobble of broadband noise, so the beat locks
sooner and holds longer. In clean sound and in reverb it finds the beat a little less well, so
it is off by default.

`beat` is meant to be in time with what is heard. A projector shows a picture a few frames
late; `offset` moves beat and bar ahead by that many milliseconds. Set it by eye: flash
something on `tick` and raise `offset` until the flash meets the kick.

The first beat of a bar is a guess: it is the beat where the sound changes most (bass lines
and chords tend to change there). With the same pattern on every beat the guess may land on
another beat; `bar_beat` and `bar` are then counted from there.

## Tempo by hand

Use `chan.tap_tempo` when there is no sound to analyse, or when the room is too loud for the
microphone. Its channels are named as on `chan.beat_analysis`: `bpm`, `beat`, `tick`, `bar`,
`bar_beat`, `beats_per_bar` and `locked`, which is always 1. To swap the two nodes, bind to the
other one. Levels, `onset` and `kick` need sound. `downbeat` is 1 in the frame a bar begins, and
`beats` counts on from the start.

**Tapping on the node.** Click the button `tap` on the node on every beat. The fourth click sets the
tempo, and the line above the buttons shows it. Then click `1` on the first beat of a bar. A click
counts when the mouse button goes down. It makes no undo step. From the control channel,
`chan.press {path}` taps and `chan.press {path, button: "downbeat"}` presses `1`.

**Tapping with the keyboard.** Add a `chan.keyboard_in` with `keys` at `space enter`. Bind `tap`
to its `key_space` and `downbeat` to its `key_enter`. Tap the space bar on every beat, then press
Enter on the first beat of a bar. Keys count while a penumbra window has the focus. A MIDI pad, an
OSC button or a `chan.button` works the same way. The buttons on the node keep working beside them.

**How many taps.** The fourth tap sets the tempo and the beat. Each further tap makes both more
exact, up to 16: after 8 taps the tempo is usually within 2 percent, after 16 within 1 percent. A
tempo 1 percent off slips by a whole beat in 100 beats. Tap again now and then, or type the tempo
if you know it. A single tap off the beat is left out. After a pause of 2 seconds a new count
starts. Fewer than four taps change nothing, so a key hit by accident does no harm.

**Tapping and typing.** You can also type the tempo into `bpm`. The later of the two counts. Tapping
does not change the param `bpm` and makes no undo step; the channel `bpm` shows the tempo in use.
The project saves the param only. To keep a tapped tempo, type it in. In show mode a tapped tempo
survives a crash restart. `node.reset` goes back to the param.

**Corrections.** The beat never runs backwards. If it is late, it jumps to the right place. If it is
early, it slows down for one beat. `tick` comes once for every beat either way. `offset` moves beat
and bar ahead by milliseconds, for a projector that shows its picture late.

## Beats of a sound file

Connect the `out` output of `audio.file` to the `audio` input of `chan.beat_grid`.
The node analyses the file ahead of playback. You can replace `chan.beat_analysis`
without changing bindings to `beat`, `tick`, `bar`, `bar_beat`, `bpm`, `beats_per_bar`,
`locked` or `coasting`. The grid also supplies `downbeat` (1 in the first frame of a bar),
`beat_index` and `bar_index`.

**Levels and hits.** The grid calculates `level`, `low`, `mid`, `high`, `onset` and `kick`
using the live tracker's default settings. During playback it reads the values at the
current position, avoiding the 20 to 30 ms delay of live analysis. `offset` advances
these values along with the beat. The channels read 0 until the analysis reaches the
playback position. On a two-hour mix the level analysis takes about 40 seconds and
uses about 9 MB in memory and in the cache.

**Finding the beats.** The node runs the Beat This! network once per file in the
background (Foscarin, Schlüter and Widmer, JKU Linz, ISMIR 2024,
[github.com/CPJKU/beat_this](https://github.com/CPJKU/beat_this)). A four-minute track
takes a few seconds and a two-hour mix takes a few minutes. The node caches the grid
for immediate use the next time you open the file. While analysis runs, `analyzing`
reads 1 and `progress` rises from 0 to 1. The panel shows a progress bar and a `cancel`
button. Both progress indicators include the level analysis.

**Twice or half the tempo.** The model sometimes counts extra beats during a hi-hat
run or misses every other beat in a sparse intro. The node compares these passages with
the surrounding tempo over roughly a minute. It removes extra beats and inserts missing
ones at regular intervals. It fills gaps of up to four beats and preserves longer breaks
and tempo changes between tracks. In one two-hour mix this corrected a half-time intro
and two double-time passages lasting 16 and 29 seconds. Run `beats.grid` to compare
`found_beats` (model output) with `beats` (corrected result).

**Bars.** The model marks possible downbeats. In DJ mixes these marks can produce bars
of one, two or five beats. For each beat, the node examines 64 neighbouring beats for
a repeating pattern of four or three beats. In one two-hour mix, the proportion of
four-beat bars rose from 79 % to 98 %. A bar can have the right length and still start
on the wrong beat. If the mix shifts by a beat, one bar of 3, 5, 6 or 7 beats accommodates
the change. A waltz uses three-beat bars. Run `beats.grid` to compare `marked_downbeats`
with the adjusted `downbeats`.

**Loops.** When `audio.file` loops, timing continues from the final beat to the first
beat of the next pass. At that point `beat_index` and `bar_index` restart. Levels
and hits also continue across the loop boundary. A hit at the very start of the file
registers on every pass.

**Using it early.** The grid fills from the start of the file. The panel shows how
far analysis has progressed. When `ready` reads 1, the grid at the current playback
position is final. To finalise a beat, the node needs about a minute of subsequent music
for tempo correction and 32 more beats for bar detection. Analysing that minute takes
about a second or two. If playback advances beyond the completed grid, `coasting` reads
1 and the beat continues at the last known tempo.

**Timing.** Set `offset` to the projector's delay in milliseconds. Since the beat times
are already known, the node can trigger `tick` that many milliseconds early.

**Overview.** The viewer shows the whole sound file above and `span` seconds around the playhead below. Switch between it and the curves with `view: overview` and `view: plot`. The waveform's colour mixes bass (red), mid (green) and treble (blue). Grey lines are bars and ticks are beats. The red line is the playhead, and the box in the upper lane is what the lower lane shows. Grey stretches have no levels measured yet. A veil with an orange line marks where the grid is not final yet. A click or a drag plays from there (`audio.seek`). While the `audio.file`'s `position` is bound to a channel, the status bar says so instead. The `overview` output is the same picture as a texture (`width`, `height`), drawn only while something reads it.

**Past the end.** A file played once (`loop` off) holds every channel at its last moment when it ends, so a world moved by `travelled` stops. Turn on `run_on` to let it fly on in the silence: `seconds` and `travelled` keep rising at the last tempo, and the other channels hold. A seek or a restart takes the file back as usual. A `chan.sequence` on `seconds` reaches its end too, so give its last step enough time.

**Sections.** Once the beats and the levels of the whole file are known, the node finds its tracks and the sections within them, in about a tenth of a second. A mix's tracks come from where the sound changes at the scale of 48 bars, sections from changes at the scale of 8. A section also begins in a bar where the bass falls away or comes back by 6 dB or more against the bar before, when one of the two bars is at the loud bass level of the file. So the strip shows a drop and a fill. `section_index` and `track_index` count from 0. `section_label` numbers the kind of sound: the same number anywhere in the file where it sounds alike. `section_letter` numbers the repeats within a track (0 is A). `phrase_bar` counts the bars of an 8-bar phrase, and `phrase` rises from 0 to 1 over it. `bars_to_boundary` and `seconds_to_boundary` count down to the next section, and `build` rises from 0 to 1 over the 8 bars before it. `section_seed` is a number fixed per label, for random looks that come back with the music. `track_phase` rises from 0 to 1 through the track under the playhead, from its first section's start to its last section's end: let something grow over a whole track. `track_bars` counts the bars since that start, with the fraction of the bar: times `beats_per_bar` it gives the beats into the track. `track_sections` is how many sections the track has, and `track_section` says which of them plays, from 0. Mixes blend one track into the next: `transition` rises from 0 to 1 through such a blend, and `transition_from` and `transition_to` are the two labels. Until the sections are found, `sections_ready` and all these channels read 0. A looped file's end counts as a boundary. On a 2 hour mix the node found about 40 tracks, 187 sections and 10 kinds. The overview's strip shows the sections, coloured by label, with their letter in the lower lane.

**Moving by the music.** `travelled` counts beats since the file's start, at a steady pace. Move a world by it: a road scrolls one cell per beat, a camera flies on, a galaxy turns. `travel_bpm` is the pace: the grid's tempo, kept between `travel_floor` and `travel_cap` (80 and 180 BPM by default) and smoothed over 1.5 s. So the world does not stop in a break without beats, and it does not jump when the next track is faster. `beat_length` is how many travelled beats one grid beat takes, 1 where the tempo is steady. Travelled beats and grid beats part slowly, through the clamps, the smoothing and bars of 3 or 5 beats. `drift` measures that: the bars the grid counts (`bar_index` plus `bar`) minus `travelled` divided by the file's usual bar length (4 for most music). To put an event on a downbeat in travelled units, place it where `travelled / 4 + drift` is a whole number; an element with a period of 2 bars takes `drift` modulo 2. A break without beats (a spacing longer than 1.5 beats of the tempo around it, which the grid leaves open) counts as one beat in the grid while `travelled` runs on. There `drift` runs evenly from its value at the break's start to its value at the end, less whole bars, and keeps those bars off after the break. So pillars and other things placed by `travelled / 4 + drift` keep moving through the break, and land on the downbeats again after it. On a 2 hour mix `drift` grows to about 43 bars, a few hundredths of a bar per bar. In a looped file `travelled` starts at 0 again in each pass.

**Energy and drops.** `energy`, `energy_low`, `energy_mid` and `energy_high` are level, bass, mid and treble on one scale for the whole file. 0 is the quietest 5 % of the file, 1 the loudest 5 %. They are smoothed: 0.05 s to rise, 0.3 s to fall. `level` and the bands follow the last four seconds, so a quiet intro reads as loud as the peak. `energy` does not: a breakdown reads lower than the full beat. `section_energy` is the mean `energy` of the section under the playhead. `drop` is 1 where a section begins with at least 0.2 more `section_energy` than the one before, for example where the kick comes back after a breakdown. It falls to 37 % within 0.5 s, so it can flash a light or kick off an effect. The `sections` table has the same mean as its `energy` column. All these channels read 0 until the sections are found. `beats.status` says `bus: {ready: true}` then.

**A section's character.** `section_change` says how strongly the music changes where the section under the playhead begins, from 0 to 1. Scale a change of the look by it: a small step of the palette below 0.3, a new element around 0.5, a new scene near 1. On a 2 hour mix every track start reads 0.84 or more. Drops and the starts of breakdowns mostly read 0.5 to 1. Most changes within a track read below 0.3. The number combines how sharply the sound changes (`strength`), the jump in `section_energy` and a track start. `section_role` says what the section does in its track: 0 intro (the first section), 1 break (few kicks, or much quieter than the rest of the track), 2 build (rises into a drop), 3 drop, 4 outro (the last section), 5 main. `section_bass` is the section's mean `energy_low`. `section_density` counts its onsets per beat: about 2 in the example track (kick, snare, hats), from 0.5 to 4 on a 2 hour mix. `section_kick` is the share of its beats with a loud kick, near 0 in a breakdown. All read 0 until the sections are found.

**Cues.** The `grid` output is a table with one row per beat: time in the file, beat, bar, beat in bar, downbeat. `beats.grid {path}` gives the same over the control channel; `beats.status` and `beats.analyze` show and start an analysis. The `sections` output is a table with one row per section: start, end, bars, label, letter, track, strength, the blend zone, energy and the character (bass, density, kick, jump, role as a word, change). `beats.grid` lists the same as `sections`, and `beats.status` counts them. The example [beat-grid](../examples/beat-grid/README.md) shows the grid beside the live tracker on the same music.

**Cues from the sections.** `beats.cues {path, sequence, level?, pieces?, transition?}` writes the steps of a `chan.sequence` from the sections a `chan.beat_grid` found. `history.undo` takes the whole edit back. `path` is the grid, `sequence` the `chan.sequence`. There is one step per section, or one per track with `level: "track"`. A step's piece is named by the section's kind (`kind0`, `kind1`, ...), by its letter (`pieces: "letter"`: `A`, `B`, ...) or by its track (`pieces: "track"`). `names` lists the pieces in number order: piece k is `in<k>` of the `tex.sequence`, and `piece` equals `section_label`. Where the music blends from one section into the next, the show cross-fades over the same seconds, and the next step begins where the blend ends. `transition: "cut"` cuts at each section start instead.

The command also binds the sequence's `clock` to the grid's `seconds`: the playhead plus `offset`, within the pass for a looped file. The show then stands at the section under the playhead, also after a seek, a loop or a change of `offset`. `hold` and `go` do nothing then. The steps are a copy: run `beats.cues` again after the sound file changes. When the grid finds no beats (no network file, a file it cannot read), it warns and `seconds` still follows the playhead, so the show still follows the music.

**An arrangement from the sections.** `beats.arrange` writes what a music stage shows in each section into a table, one row per section. Example: `{path: "/grid_beats", table: "/arrangement", sequence: "/cues", slots: {floor: ["/blocks", "/mountains"], sky: ["/galaxy", "/sun"], mid: ["/glider"]}, stage: "/stage"}`. The table is a `table.text` in csv: `start` and `end` in seconds, `role`, `change`, then the `presence` of each element (0 to 1; the column is named like the element's node), `warmth` and `intensity` (0 to 1). Each slot shows one element at a time, the first one at the start. At a boundary with `change` below 0.3 only the colour moves on. From 0.3 one slot swaps to its next element, the slots taking turns. From 0.7 every slot swaps. An element on for `dwell` sections (default 3) also swaps at the next boundary from 0.3, even when it is not its slot's turn, so a slot with many elements shows each of them; `dwell: 0` turns this off. The colour walks on at every boundary by `change` times 0.25 and never walks back; `warmth` goes from 0 up to 1 and down again along that walk. The role sets the rest: an intro or outro is calm (floor at 0.4, `intensity` 0.3), a break empties the floor and dims the sky to 0.6, a drop shows everything at `intensity` 1. Elsewhere `intensity` is the section's energy. The slots named `sky` and `mid` follow the sky's rules: they stay on through a break at 0.6 and are fully there in an intro or outro. Every other slot follows the floor's rules, `ceiling` too. A glider in `mid` then keeps flying through a breakdown.

**Opening.** The file's first section does not start with everything at once. It brings its slots in one after another, each on a bar start: first the sky, then the `mid` slot, then the floor and the other slots, the ceiling last. Each step gets a row of its own and lasts at least 2 bars; a short first section brings several slots in together. Each step fades in over its first bar. The steps count as one section for `dwell`. `opening: false` starts with every slot on.

**Weights.** A slot of many elements shows each one rarely. Give an element a weight to show it more often: write `{path: "/glider", weight: 3}` in place of `"/glider"`, as in `mid: [{path: "/glider", weight: 3}, "/particles", "/debris"]`. An element of weight 3 comes on three times as often as one of weight 1. The default is 1, the most 100. A swap takes the element owed the most turns, never the one already on, so a heavy element's turns spread out evenly. With equal weights a slot goes through its elements in order. The same file always gives the same table. The `post` slot ignores weights.

**Elements per stage.** With several stages, an element may not suit every one: a sun on the horizon looks wrong at the end of a tunnel. Name the stages it may show in: `{path: "/sun", stages: ["/stage"]}`, with paths from the `stage` list. In a row whose stage is not in its list the element stays at presence 0, and its slot shows another element there: a swap passes it by, and when the stage changes to one it does not show in, the slot moves on to its next element. A slot left with no element for the stage stays dark. `weight` and `stages` go together: `{path: "/sun", weight: 2, stages: ["/stage"]}`.

**Stand-ins.** An element may take another element's place on some stages: `{path: "/equalisers", stages: ["/tunnel"], instead_of: "/bars"}`. The other element may be in any slot, here `/bars` in `sky` and `/equalisers` in `mid`. On the stand-in's stages it shows wherever `/bars` would, with the same presence, and `/bars` stays at 0 there. So the two never show at once. A stand-in takes no turns of its own: every other cell of the table stays as it was without it. Elsewhere the stand-in stays at 0. A stand-in cannot stand in for a stand-in, and the `post` slot takes none.

**Companions.** An element may come along with another one: `{path: "/traps", stages: ["/tunnel"], with: "/glider"}`. A companion takes no turns either. It shows only where all of this holds: one of its stages shows, the row is a build or a main section with energy below 0.8, `/glider` is on and is the only element of its slot that is on, and the stage does not change in the row before or after. There it takes the glider's presence, and the row's `flight` column says 4. Every other cell of the table stays as it was without it. A companion cannot come with a stand-in or with another companion, and the `post` slot takes none. The library's [mid_traps](../library/README.md#mid_traps) is such a companion: laser beams in the tunnel that the glider weaves through.

**Extras.** An element may come now and then by itself: `{path: "/rings", stages: ["/ascent"], extra: "lively"}`. An extra takes no turns either. With `lively` it shows in drops, builds and main sections with energy 0.8 or more; with `calm` in intros, outros and breaks; with `steady` in main sections with energy below 0.8. No row is of two kinds, so extras of different kinds never show together. Of those rows it takes every second stretch on each of its stages, the first stretch included. A stretch is the rows of that kind that follow each other. It shows with its slot's presence for the row, so in the sky and mid slots at 0.6 through a break. The rows on either side of a change of stage leave it out. Every other cell of the table stays as it was without it. An extra cannot stand in for or come with another element, and the `post` slot takes none. The library's [mid_rings](../library/README.md#mid_rings) is a lively extra on the ascent, [outside_ships](../library/README.md#outside_ships) a calm one, and [outside_megastructure](../library/README.md#outside_megastructure) a steady one.

**A base.** A slot may hold one element that stays on under all the others: `{path: "/stars", base: true}`. The base never takes a turn of its own. It shows in every row with the presence its slot has there: 0.4 in an intro or outro of the floor, 0.6 in a break of the sky, off where a break empties the floor. `stages` limits it as any element. An empty section keeps no base. The other elements of the slot take their turns as if the base were not in the list, so every other cell of the table stays as it was without it. A slot takes one base at most and needs one element besides it. A base cannot be a stand-in, a companion or an extra, and the `post` slot takes none. A companion comes with its element even while the base is on. Use a base for something that makes the place, such as the stars of a night sky, so the sky is never empty under the glow or the clouds.

**Apart.** `apart: [["/gates", "/rings"]]` keeps two elements of different slots out of the same row. Where both would be on, the first named gives way for that row: its slot shows the element its next swap would bring, with the same presence. The rings stay, and the gates' turn comes back later. Every other cell of the table stays as it was without the pair. The first named needs turns of its own, so it cannot be a base or an extra. Neither can be a stand-in, a companion or in the `post` slot.

**Post, camera, emptiness and stages.** The slot `post` holds effects over the finished picture, such as `post_scanlines`. Each of its elements is on or off by itself, so several can be on at once. All are off in an intro, outro or break and all come on at a drop. Elsewhere a swap of the slot switches its next element on or off, and a change from 0.7 switches every one. The `camera` column picks one of the stage's six camera presets: 0 in a main section, 1 in a build, 2 on a drop, 3 in a break. Intros, outros and a main section that starts a track take a variant, 4 and 5 by turns from track to track. Emptiness: a boundary of 0.7 or more into a main section, after at least 3 full sections, may leave only the stage and one slot. The chance is `change` times 0.5, drawn from the section's seed, so the same file always gives the same table. The `stage` column says which of several stages shows. It changes only at a track start with `change` 0.8 or more, and at most once in 8 minutes (`stage_gap` sets another time). It walks to the next stage in the list and back again (0, 1, 2, 1, 0), so every change goes to a neighbour. With one stage it stays 0. The `gaps` column says how much of the floor breaks off into gaps: 0.3 in a build, 0.6 in a break, 0 in every other section. It binds the stage's `gap`, so the gaps open and close through the fades. Give other shares as `gaps: {"build": 0.5, "break": 0.8}`. The `flight` column says how the glider flies: 0 along the lane's turns, 1 straight down the lane's middle, 2 along the turns with a roll on a downbeat, 3 straight with a lean on each downbeat, 4 along the free corridor of a companion's beams. A break flies straight, a drop rolls and a build leans. Intros, outros and main sections take 0, 1 and 3 by turns from track to track. A row where a companion shows takes 4. It binds `flight` on every element that has that param, through `_pick`, and the glider glides to the new flight. The `see_through` column says how far a stage with walls opens them, so the sky shows through: 1 in every second stretch of breaks and builds on each stage (a stretch is the break and build rows that follow each other, the first stretch opens), 0 elsewhere. The rows on either side of a change of stage keep the walls closed, so one stage never fades into the next with its walls open. It binds `see_through` on every stage that has that param, such as the library's [stage_tunnel](../library/README.md#stage_tunnel), through `_mix`, so the walls open and close through the fades.

**A single song.** The rules above suit a long mix with many sections. One song of a few minutes has few sections, so little swaps. Three options change that. All three are off by default, and without them the table stays the same.

- `find_break: true` looks for a stretch without bass. A stretch counts when the low band of its bars lies at least 10 dB below the file's loud bass level, for at least 4 bars, with bass before and after it. Such a stretch becomes a row of role `break`, and the next row is a `drop` with `change` 1, which swaps every slot. The fade into the drop ends on its first beat. A section start within 2 bars of the stretch's start becomes its start. The section finder often takes a deep break for a new track: a track start at the break stops counting, and an `outro` right before it becomes `main`. The reply lists the `breaks` in seconds. The `sections` output of the grid keeps its own roles.
- `split_bars: 8` cuts each section at every 8th bar start, so a song of 5 minutes at 120 BPM gets about 20 rows. Each new boundary has a `change` of 0.3: one slot swaps there, and `dwell` counts the new rows. At a boundary between two sections every slot swaps, however small its `change`. A rest under half of `split_bars` stays with the row before it. A break stays one row. Only the first row of a drop stays a `drop`; the rows after it are `main`. Each row gets its own `energy`, so `intensity` follows the music.
- `stage_gap: 120` sets the least time between two changes of stage, in seconds, in place of the 480 s default. With `find_break` the stage may also change on the drop after a break, where the `change` of 1 passes the limit of 0.8. A stage fade of 4 s has its middle on the drop.

Example: `{path: "/grid", under: "/arrangement", slots: {...}, stage: ["/valley", "/synthwave"], switch: "/stages.index", find_break: true, split_bars: 8, stage_gap: 120}`.

**In a component.** `under: "/arrangement"` keeps everything the command writes in that component, and creates the component when it is missing. The table is `/arrangement/table`, the sequence `/arrangement/cues` and the readers `/arrangement/table_now` to `/arrangement/table_pick`. `table` and `sequence` are then optional. A rerun finds the nodes there.

To move a project over, add `under` to the call it already uses, for example `table: "/arrangement", sequence: "/cues", under: "/arrangement"`. The table, the sequence and the table's readers move into the component and get these names, also when the component takes the table's old name. Bindings keep working. A wire that leaves runs through a new output of the component, such as `table_mix_out`. The reply lists the moves under `moved`. The table is written again by the rerun, so hand edits are lost as in any rerun. The nodes must stand beside the component. A component of that name that exists already next to a table outside it is an error: rename or delete one of them.

**Lights for the room.** `lights: "/room"` (a path or a list) gives the arrangement to what lights the room beside the stage, such as the library's [room_lights](../library/README.md#room_lights). The `pattern` column says what its picture for the room's columns shows: 0 stripes in an intro, an outro and a break, 2 a chase in a build, 1 a pulse on a drop, 2 and 1 by turns from track to track in a main section. It binds `pattern` through `_pick`, and `warmth` and `intensity` through `_mix` where the light has them. So the room's colour and brightness move with the stage's. A light without a param `pattern` is an error. The route of its channels into DMX lights is in [DMX](dmx.md#lights-from-a-music-stage). To see the room before standing in it, wire the stage's picture and the light's `pattern` and `colours` into the library's [previs_room](../library/README.md#previs_room). Record that with an `out.video` to watch the whole arrangement in the room.

Edit the table by hand to change a row: the picture follows at once. Running `beats.arrange` again overwrites the table. The command also fills `sequence` with a step per row, its `clock` on the grid's `seconds`, and creates readers beside the table: `<table>_now` and `<table>_next` read the row under the playhead and the one after it, and `<table>_mix` blends them by the sequence's `mix`. `<table>_mix` has one channel per number column. It binds each element's `presence`, `warmth` on `stage` and on each element that has it, and with `intensity: "/stage.dim"` that param too. `<table>_pick` (with `_half`, `_snap` and `_jump`) jumps from one row to the next half way through each fade, for the columns that are a number of something: it drives the stage's `camera`, the glider's `flight`, and with `switch` the param that picks the stage. `stage` takes one path or a list of stages side by side; `switch: "/stages.index"` binds a `tex.switch`. With `blend` on the switch, and on a `tex.cross` (two stages only), the switch follows `_mix` and fades between neighbours; otherwise it follows `_pick` and cuts. `switch` and `intensity` also take a list of params, each bound the same way, e.g. `switch: ["/stages.index", "/lanes.index"]`. The library's [two stages](../library/README.md#a-stage-for-music) shows how the mid and sky elements follow the switch. A fade into the next row lasts the blend zone, at least `fade_min` seconds (default 2), also where the music cuts: elements sink and rise over that time. Where the stage changes, the fade lasts at least `stage_fade` seconds (default 4), so the change from one stage to the next can be seen. `start` and `end` in the table only show where a section lies; the fades come from the steps, which `beats.arrange` writes. `warmth` is a line between the stage's warm and cold palette for now.

## Tips

- Analyse one channel with `channel` (e.g. `ch1`) when the others carry something else.
- `chan.filter` smooths a channel; `chan.math` scales it. To
  [even out loud and quiet music](nodes/chan.filter.md#median-largest-and-smallest), divide a level
  by its largest value of the last seconds (`type` `max`).
- `chan.envelope` in `trigger` mode turns `onset`, `kick` or a beat's `tick` into a flash:
  attack, decay, `hold`, release, each in seconds.
  When one hit triggers it twice, raise `pause`, the shortest time between two starts, or
  `hysteresis`, how far the level must fall before the next hit counts.
- `chan.trail` after the analysis keeps its last seconds as samples; the viewer and the
  trail's own body plot them with a lane per channel, so `bpm` does not flatten the levels.
- The level meters in Helpers should stay out of the red. A microphone close to the speakers
  clips; turn down its gain.
