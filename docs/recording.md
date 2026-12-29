# Recording

Use `out.video` (Tab > out > video) to record a show as it runs. You can edit the
recording, share it or play it back in penumbra with `tex.video_file`.

## Recording

1. Connect the image you want to record to `out.video`. Usually this is the same image
   you send to the projector.
2. Press **record** at the top of the parameter panel or run `video_out.start {path}`.
   The status row shows the filename, elapsed time, frames written and dropped, and
   encoder speed.
3. Press **stop** or run `video_out.stop {path}` to finish writing the file.

**File location.** Leave `file` empty to save to `recordings/<node name>.mp4` (or `.mov`)
in the project folder. If the file exists, the next recording gets a suffix such as
`<name>_2` or `<name>_3`. Check the status row for the actual filename. If you omit the
extension, the codec determines it.

**Stopping safely.** Deleting the node, closing the project or quitting the app also
finishes the recording. The app waits up to 5 seconds on shutdown. Closing the console window
on Windows also quits the app and finishes the recording, but Windows allows about 5 seconds
for everything. Ctrl+C in the console on Windows finishes the recording too. A second Ctrl+C
while the app closes, a crash or a power failure can leave the file unplayable.

**When the disk fills up.** A movie file plays only once its index is written, and the index
comes last. The recorder checks the free space every 2 seconds. It stops by itself and
finishes the file while there is still room for the index: at about 300 MB free with H.264,
at about 800 MB with ProRes 422 HQ at 1080p60. Long recordings, high data rates and
several recordings at once raise that figure.

The node warns when the space lasts for less than 30 minutes at the present rate, or when
less than 1 GB is left before the recorder stops. After the stop, free some space and switch
`record` off and on. With too little space at the start, no file is created and the node says
so. Some network drives don't report their free space. The recorder can't warn there, and a
full drive can cost the file.

**When a recording fails.** If an error ends the recording, for example a graphics card that
takes over 5 seconds to deliver a frame, the recorder finishes the file as far as it got. It
then starts the next numbered file with the same settings. The node warns, gives the reason
and names the files that belong together. `video_out.status` lists the earlier files under
`parts`.

The first new file starts after 1 second. If errors follow within a minute of a start, the
waits grow to 5, 30, 120 and 300 seconds, and the recorder then gives up. It also gives up
after 50 errors in one recording. What happens during a wait isn't recorded. A full disk
starts no new file. With `loop` set, only the last file is looped.

**Automatic recording.** Bind `record` to a channel from an OSC button, timer or beat
tracker. Switching the channel on starts a new file and switching it off finishes the
file. While the binding is active, the button is disabled and the commands return an
error. Otherwise both the button and the commands edit `record` like any other
parameter. Undoing a start stops the recording.

Projects always open with `record` off, regardless of the saved value. A bound `record` follows
its channel from the first frame. If the picture isn't ready yet, the recorder waits for it, and
after a second the node says so.

If recording can't start, or has given up, the node displays the reason. Switch `record` off and
on to retry.

**In show mode.** The [show screen](getting-started.md#show-mode) has a **record** button for every
`out.video` and `out.audio_file`. `video_out.start` and `video_out.stop` work too. A recording that
is already running when you turn show mode on goes on. After a restart these recordings stay off.

To let a recording go on by itself after a restart, drive `record` with a button instead. Set it up
before you turn show mode on:

1. Add a `chan.button`. Set its `mode` to `toggle`, turn `show` on and set `label` to `record`.
2. Bind `record` on the `out.video` to that button.

The button appears on the show screen. The first press starts a new file and the second press
finishes it. `penumbra-cli ctl chan.press path=/button1` does the same from outside.
`video_out.status` still works in show mode and tells you whether the recording runs.

If penumbra restarts while the button is on, the button stays on. The recording goes on in a new
file as soon as the first picture is there. If the clock is paused after a crash, the new
file gets its frames once the clock runs again. The file from before the crash can be unplayable.

**Between recordings.** While `record` is off, the node doesn't request video frames.
A branch used only for recording, such as a separate view of the room, stays idle until
the first frame of a recording. A video file on that branch may take a frame or two to
catch up. The recorder counts those frames as dropped.

## Codecs

| `codec` | file | what for | size at 1080p60 |
|---|---|---|---|
| `h264` (default) | MP4 | watching, sharing; any player opens it | 0.1 to 10 MB/s, depending on the picture |
| `prores_422` | MOV | editing: every frame a keyframe, 10 bits | up to about 37 MB/s |
| `prores_422_hq` | MOV | editing at a higher quality | up to about 55 MB/s |
| `prores_4444` | MOV | with transparency: alpha kept, 4:4:4, 12 bits | up to about 83 MB/s |

By default, `h264` uses [NVIDIA hardware encoding](#h264-on-the-graphics-card) when
available. Otherwise it uses the CPU. ProRes always uses the CPU. The speed of FilmCraft's
Rust CPU encoders depends heavily on image complexity. The measurements below used a
Ryzen 7 5800X3D (8 cores, 16 threads), 14 encoder threads and 1920 x 1080 frames,
with no show running.

| picture | `h264` | `prores_422` | `prores_422_hq` | `prores_4444` |
|---|---|---|---|---|
| calm (a recorded projection show) | 187 fps | 165 fps | 162 fps | 135 fps |
| busy (the curl-noise example) | 81 fps | 46 fps | 42 fps | 29 fps |
| very busy (a zooming Mandelbrot set) | 88 fps | 48 fps | 44 fps | 26 fps |

The H.264 measurements used the `balanced` preset. During a show the encoder shares
the CPU with the rest of the application. In a live test with the curl-noise example,
`prores_422_hq` encoded about 39 frames per second and dropped 40 % of the frames.
Recording added about 0.4 ms per frame to the cook thread. For complex scenes in real
time, try `h264`. ProRes works best with simpler images, smaller frames or lower rates.

## Sound

The `audio` parameter selects the source for the soundtrack.

- `auto` (default) uses `input` if the `audio` input is connected and `all` otherwise.
- `input` records the signal connected to `audio`. You can record without playing anything
  through the speakers. An `audio.file` connected only to `out.video` still follows the
  show clock. If nothing is connected, the node displays a warning and records silent video.
- `all` mixes the output of every `out.audio` after each node's room effect, `level`,
  `mute` and limiter. The global `audio.mute` command silences only the speakers.
  If the project has no `out.audio` nodes, the recording has no audio track.
- `off` omits the audio track.

When the recorder uses its `audio` input, it continues to process audio between recordings
so playback stays in sync. With `all` or `off`, it doesn't request audio from that input.

For sound without a picture, `out.audio_file` writes a WAV file (see
[Recording sound to a file](audio.md#recording-sound-to-a-file)).

| `codec` | sound | why |
|---|---|---|
| `h264` (MP4) | AAC-LC, 320 kbit/s, stereo | every player opens it |
| ProRes (MOV) | PCM, 24 bits, stereo, uncompressed | editing programs expect it beside ProRes |

The recorder writes stereo. It duplicates mono across both channels and discards any
channels beyond the first two. The first audio block sets the sample rate, usually
48,000 Hz. The recorder skips and counts later blocks at other rates and displays a
warning. AAC supports only standard sample rates, including 44,100 and 48,000 Hz. At an
unsupported rate, MP4 omits the audio track and the status explains why. MOV accepts
any rate.

**Synchronisation.** Audio and video use the same show clock. Dropping video frames
doesn't interrupt the audio. Pausing the clock pauses both.

- After a jump backwards or more than one second forwards, recording continues without a gap.
- For a forward jump of less than one second, the video holds the previous frame. Audio
  fills the gap with silence or, for jumps up to half a second, the skipped audio.
- MP4 audio can extend up to 21 ms beyond the final frame because AAC uses blocks of
  1024 samples.

`video_out.status` shows the sound under `audio`: `codec`, `rate`, `sources` (the `out.audio`
nodes playing, or 1 for a wired `audio` input; 0 records no sound), `seconds`, and the samples
of silence put in or left out at jumps.

### H.264 on the graphics card

`encoder` (under more) says where H.264 is encoded:

- `auto` (default): on the graphics card's video encoder (NVIDIA NVENC) when there is one,
  else on the CPU.
- `cpu`: always on the CPU, with `threads` threads.
- `gpu`: always on the graphics card. Without one, the recording fails and says why.

NVENC uses dedicated hardware, so encoding has little effect on rendering. In one test,
a two-hour recording of a synthwave stage at 2560 x 1440 and 60 fps dropped 26 % of
frames on the CPU and none on the GPU.

The status row shows `GPU encoder` or `CPU encoder`. If `auto` uses the CPU, hover over
the row to find out why. Possible causes include a missing NVIDIA card, a driver older
than 531, an unsupported resolution or a lack of free encoder sessions. GeForce cards
support only a few concurrent sessions.

The following test used an RTX 3090 at 80 % of its power limit (280 W) and 300 frames of
moving bands with noise at 2560 x 1440, with no show running. The GPU figures measure
frames written per second because `encoder_fps` in `video_out.status` measures only the
recording thread's own time.

| `preset` | card: frames per second | card: file | CPU: frames per second | CPU: file |
|---|---|---|---|---|
| `fast` | 207 | 5.5 MB/s | 66 | 1.7 MB/s |
| `balanced` | 126 | 8.8 MB/s | 35 | 18.5 MB/s |
| `best` | 124 | 12.0 MB/s | 11 | 16.9 MB/s |

Inside the running app the synthwave stage recorded 90 s at 2560 x 1440 and 60 fps with
`preset` fast: 5402 frames, none dropped, 2.3 MB/s. On the card, the presets are NVENC's P4, P5
and P6 at constant quality 23, 20 and 18, High profile, a keyframe every 2 seconds and no
B-frames. Every preset keeps up there; they trade file size for detail.

### H.264 presets

For CPU encoding, `preset` controls the balance between speed, file size and quality.

- `fast` (default): Baseline profile, constant quality 23, the encoder's quickest search. The
  files are no larger (often smaller) than balanced's; fine detail is a little softer.
- `balanced`: High profile, constant quality 18, the quickest search.
- `best`: High profile, quality 18, a wider search; about a third slower than balanced again,
  so for calm pictures, smaller sizes or lower rates.

Recorded at 1920 x 1080, 60 frames per second, inside the running app (12 s each, 14 encoder
threads, same machine), the encoder's own speed and the share of frames dropped:

| picture | `fast` | `balanced` | `best` |
|---|---|---|---|
| the demo (reaction-diffusion) | 105 fps, 0 dropped, 1.5 MB/s | 73 fps, 0 dropped, 3.6 MB/s | 50 fps, 16 % dropped |
| full-screen colour noise, 5 octaves, moving | 91 fps, 0 dropped, 1.9 MB/s | 74 fps, 0 dropped, 2.6 MB/s | 52 fps, 13 % dropped |
| the curl-noise example | 75 fps, 0 dropped, 7.2 MB/s | 62 fps, 0 dropped, 13.5 MB/s | 22 fps, 59 % dropped |

The debug build records as fast as the release build: the encoders are always built optimised.

`threads` (under more) sets the encoder threads; automatic (0) takes all logical cores but
two. With 8 a curl-noise recording dropped a third of its frames.

## When the encoder falls behind

If the encoder falls behind, the show continues. The GPU converts frames and transfers
them to a short queue without blocking playback. When the queue fills, the recorder
drops frames. The status row and node warning show how many. The previous frame stays
on screen longer in the file to keep the recording in sync.

For fewer drops, try `h264` with the `fast` preset, lower `rate` or reduce the resolution
(set `size` to `fixed` and adjust `width` and `height`). For CPU encoding, increasing
`threads` may also help.

## Rate, time and size

- `rate` 0, shown as "show rate (60 Hz)", records at the show's rate; any other value is the
  file's frames per second. Frames follow the show clock: frame k is the picture k / rate
  seconds after the start. While the clock is paused nothing is recorded. When the show runs slower than `rate` (a heavy network),
  frames last longer (counted as **skipped**); a jump back in time or of more than a second
  forward continues the file without a gap. The sound follows the same clock (see Sound).
- `size` input records at the input's size when recording starts (rounded down to even sides);
  `fixed` scales the input to `width` x `height`, aspect not kept. The size of a running
  recording stays: an input that changes size is scaled to it.

## Looping a recording

A media player that repeats a recording jumps from its last frame back to its first. With
generative content the jump shows: noise never returns to the same picture. A loop is a copy
of the recording made so that a player can repeat it without that jump.

**Automatically:** set `loop` on the `out.video`. When recording stops, the node writes
`<name>_loop.mp4` (or `.mov`) beside the recording and shows "looping..." until it is done.
`video_out.status` shows the loop under `loop`. The params count as they are when recording
stops.

**By command:** `video.loop {file, method}` loops any movie file; `video.loop_status` reports
progress and the result. A loop never overwrites a file.

| method | what it does | use it when |
|---|---|---|
| `cut` | keeps the stretch whose end looks most like its start, at least `loop_min` long (half the recording unless set) | the content comes back to similar pictures: slow noise, rotation, cycles |
| `fade` | cross-fades the last `loop_fade` seconds (1 s) into the start | anything; the fade can show as a soft double picture |
| `pingpong` | plays forward, then backward | the content still looks right played backward |
| `cut_fade` | cuts, then cross-fades over the seam | `cut` alone leaves a small jump |

**What cut cannot do:** content that drifts away and never returns has no good cut. The
status gives the seam's `score` and the recording's `motion`, both as mean luma differences.
A `score` no larger than `motion` makes a seam as smooth as any other frame change. A much
larger `score` shows as a jump: use `fade` or `cut_fade`, or record longer, which gives `cut`
more to choose from.

**Players:** many media players stutter at the loop point whatever the file holds. Try the
player before the show. An H.264 file can only start playing at a keyframe: every loop starts
with one and has one every 2 seconds. ProRes has a keyframe on every frame.

**Sound:** a loop has no sound, even when the recording has. Cutting, fading or playing sound
backward at the seam would be heard.

**Time:** the loop runs in the background, on the CPU. A 10 s 1080p60 H.264 recording took 6
to 18 s, depending on the method (pingpong writes twice the frames).

## Colour

Pictures in penumbra are linear light. The recording encodes them with the sRGB curve, the
BT.709 matrix and video range, and tags the file BT.709, as players expect; `tex.video_file` reads
such a file back with the same curve, so a recording played in penumbra looks as it did when
recorded. Values above 1 are clipped. Without alpha (H.264, ProRes 422) the picture is taken
over black; ProRes 4444 keeps the alpha channel.

## Not yet

A recording can use either the `audio` input or the combined output of every `out.audio`
node. To include both sources, mix their signals with `audio.mix` and connect the result
to the recorder's `audio` input.
