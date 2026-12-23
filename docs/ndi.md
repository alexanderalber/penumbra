# NDI

Use NDI® to send video and audio over a network. You can include a PTZ camera or a
presenter's laptop in a mapping, display the show on another computer running penumbra,
or send the output to a streaming PC.

Other supported programs include OBS, vMix, Resolume, TouchDesigner and the free NDI
Tools (Studio Monitor, Test Patterns and Screen Capture). NDI also works between programs
on one computer. If you only need video and both programs use the same Windows GPU,
[Spout](spout.md) avoids the overhead of network encoding.

NDI® is a registered trademark of Vizrt NDI AB. More about NDI and its tools:
[ndi.video](https://ndi.video/).

## What you need

NDI is not part of penumbra. Install **NDI Tools** ([ndi.video/tools](https://ndi.video/tools/))
or only the **NDI Runtime** ([ndi.link/NDIRedistV6](http://ndi.link/NDIRedistV6)) on every
machine that sends or receives. penumbra finds it through the `NDI_RUNTIME_DIR_V6` variable
the installer sets (or in NDI's usual folders); without it the two NDI nodes fail with a
message saying where to get it, and everything else works as before. `ndi.sources` on the
control channel reports the runtime it uses.

The machines must reach each other on the network. The first time a node sends or receives,
Windows may ask whether penumbra may use the network: allow it for private networks. Sources
are found by mDNS on the local network; a discovery server, if your network uses one, is set
up with NDI Access Manager and used by penumbra as well.

## Sending: `out.ndi`

Add `out.ndi` (Tab > out > ndi) and connect an image. Once the node processes its
first frame, other programs list the source as `MACHINE (name)`.

- `name`: what receivers see after the machine's name. Empty: `penumbra` and the node's name,
  such as `penumbra ndi1`.
- `alpha`: `opaque` (the default: composited over black), `straight` (the receivers get the
  transparency, as NDI defines it) or `premultiplied`. Sending alpha costs about twice the CPU
  and some 10 ms of latency (measured at 1080p60), and most receivers ignore it, so leave it
  `opaque` unless a receiver uses the transparency.

A frame is sent whenever the input changes, announced at the show rate; receivers keep the last
one meanwhile. The source disappears when the node is deleted or its project closed.

### Sound

Connect `audio.file`, `audio.mix`, `audio.device_in` or any other audio source to the
`audio` input. OBS, vMix and other receivers then get both audio and video from one source.

- The node preserves integer sample rates from 8,000 to 192,000 Hz and sends up to
  16 channels. If the receiver requires 48,000 Hz, insert `audio.mix` before `out.ndi`
  and set `rate` to 48000.
- With audio connected, every video frame and audio block carries a timestamp from the
  show clock. Receivers can use these timestamps to synchronise playback.
- To use the same source for speakers and NDI, connect it to both `out.audio` and
  `out.ndi`. The room effect, level and limiter on `out.audio` affect only the speakers.
- If the network or computer can't keep up, the node drops audio blocks and displays
  a warning with the number dropped.

## Receiving: `tex.ndi_in`

Add a `tex.ndi_in` and pick the source in the **...** menu next to `source`, which lists the
sources on the network and fills in as they answer (give it a second after the first opening).
`source` also takes a part of the name, such as `OBS`; empty takes the first source. The
texture has the source's size and follows it when it changes.

- `bandwidth`: `full` (the stream as sent) or `low` (a smaller stream the sender offers beside
  it, for previews and multiviews on a busy network).
- `alpha`: how the source's transparency is taken: `straight` (NDI's), `premultiplied`, or
  `opaque` to ignore it.

The picture stays live while the show is paused, like a camera's.

If NDI refuses the connection, the node shows the error and tries again after a quarter of a
second, then with longer pauses of up to 4 seconds.

The `audio` output preserves the source's sample rate and channel count (`ch1`, `ch2`,
and so on). Each update delivers the samples received since the last update, just like
`audio.device_in`. For example, connect it to `chan.beat_analysis` to drive visuals from
a DJ's NDI feed. The node only buffers audio while another node reads the output.

`ndi.sources` lists the names and addresses of available sources, including penumbra's own.

## Colour

penumbra works in linear light with premultiplied alpha; NDI carries display-ready colour as
Y'CbCr 4:2:2 (video range, BT.601 for SD, BT.709 for HD, BT.2020 above 1080p) and straight
alpha. Both nodes convert on the GPU, so a picture looks the same on both sides.

## Latency and load

Measured on one machine (Ryzen 5800X3D, RTX 3090), 1080p60, NDI 6.3:

| | CPU (of one core) | latency |
|---|---|---|
| sending without alpha | about 10 % | |
| sending and receiving without alpha | about 11 % | 2 to 5 ms (median), under 12 ms |
| sending and receiving with alpha | about 25 % | about 15 ms |

Latency is from handing a frame to NDI to receiving it, on the same machine; a gigabit network
adds little. A 1080p60 stream takes roughly 100 to 150 Mbit/s, so use wired gigabit Ethernet,
not Wi-Fi, for full streams.

## How it works

**Sending.** A GPU compute pass converts the image to UYVY with an optional alpha plane.
A small ring of buffers transfers the data to the CPU while the cook thread continues.
A separate thread passes the frames to NDI for compression and transmission. If all
buffers are busy, the node skips a frame.

**Receiving.** A separate thread receives frames from NDI and retains only the latest.
When the node runs, it uploads that frame to the GPU for conversion.
