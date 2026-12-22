# DMX

Use `out.dmx` (Tab > out > dmx) to control lights through an Enttec Open DMX USB
interface or over the network via Art-Net, sACN or DDP. To control penumbra from a
lighting desk, use `chan.dmx_in` (Tab > chan > dmx_in). It converts Art-Net or sACN
slots into channels you can bind to parameters. See [Receiving](#receiving).

## Setting up

1. Connect your channels to `out.dmx`. Set `address` to the first slot on the fixture.
   The first channel controls that slot and the remaining channels control consecutive
   slots. Use `chan.merge` to combine sources and `chan.select` and `chan.rename` to
   select, order and name the channels.
2. Set `values` to `unit` for dimmers and colours in the range 0 to 1. The node scales
   these values to 0 to 255. Choose `byte` if your channels already use 0 to 255.
   In both modes the node clamps values outside the range.
3. Choose a `protocol`.
   - `open_dmx` sends one universe through an Enttec Open DMX USB. The `universe`
     setting has no effect. Leave `port` empty to use the first FTDI FT232R device.
     If several are connected, run `dmx.ports` and enter a port such as `COM5` or
     `/dev/ttyUSB0`.
   - `art_net` sends to `host` or broadcasts if you leave `host` empty. Set `universe`
     to the Art-Net port address. Numbering starts at 0.
   - `sacn` sends to `host` or to each universe's multicast group if you leave `host`
     empty. Universes start at 1.
   - `ddp` requires a pixel controller such as WLED at `host`. DDP addresses bytes
     directly. Set `address` to the byte for the first channel. Each RGB pixel uses
     three channels.

For `host`, use an IP address or `localhost`, optionally followed by `:port`. Other
hostnames are unsupported. The node greys out unused parameters and explains why in
their help text.

If the channels extend past slot 512, Art-Net and sACN continue in the next universe
(up to 64 universes). Open DMX USB omits the extra channels and displays a warning.

## Trying it without a light

To test both nodes on the same computer, set `out.dmx` to `protocol` `art_net` and
`host` `127.0.0.1`. Add `chan.dmx_in` with its defaults (Art-Net, universe 1).
The `ch1` channel shows the value sent to slot 1. For example, 0.5 arrives as 0.502
because the closest 8-bit value is 128 out of 255.

To inspect the slots in QLC+, remove `chan.dmx_in` first. Only one program can listen on
port 6454 at a time. In the QLC+ Inputs/Outputs tab, enable ArtNet input on 127.0.0.1 and
open the DMX Monitor. QLC+ counts universes from 1, so set `universe` on `out.dmx` to
0 to send to QLC+ universe 1.

## Lights from a music stage

The library's `room_lights` gives channels for lights from a music stage's arrangement: an
accent colour (`red`, `green`, `blue`), a deep colour (`red2`, `green2`, `blue2`), a dimmer
`level` that pumps on the beat, `beat`, `build`, `drop` and more ([room_lights](../library/README.md#room_lights)).
To drive a light with four slots (dimmer, red, green, blue) from address 1:

1. Wire the music bus into the component: `node.connect {"from": "/grid", "to": "/room",
   "input": "bus"}`. Let `beats.arrange` drive it with `lights: "/room"`.
2. Add a `chan.select` with `channels` `level red green blue` and wire the component's `colours`
   output into it: `node.connect {"from": "/room", "output": "colours", "to": "/fixture"}`.
3. Wire the `chan.select` into an `out.dmx` with `address` 1 and `values` `unit`.

The order in `channels` is the order of the slots. A second light at address 5 takes its own
`chan.select` and `out.dmx`, for example `level red2 green2 blue2` for the deep colour. Without a
light, check the slots as [Trying it without a light](#trying-it-without-a-light) says: Art-Net to
`127.0.0.1` and a `chan.dmx_in` with `count` 4.

## How it sends

Each target (port or network address) has a dedicated thread that sends the latest
frame `rate` times per second (default 30). Transmission continues even when the values
stay the same or the show is paused. Open DMX USB has no frame buffer and sACN receivers
time out if a source stops transmitting. Removing the node stops transmission. How a
fixture responds to signal loss depends on its settings. Most hold the last values.

Several `out.dmx` nodes can share a target. For example, use one node per fixture.
If two nodes write to the same slot, the node added later takes precedence and both
display a warning.

If you unplug the Open DMX USB or another program has its port open, the node reports
an error and tries to reopen the port every second.

## The Open DMX USB

The interface has no processor of its own. penumbra generates the entire DMX signal,
including the break, through the FTDI chip. Sending a full universe takes 22.6 ms plus
about 5 ms for the break and a timing margin. That allows about 35 frames per second.
A rate of 30 leaves some headroom.

`dmx.status` reports the measured rate, minimum, mean and maximum intervals between
frames, and the time spent on the break and the write. Windows normally installs the
FTDI virtual COM port driver automatically.

## Receiving

Select Art-Net or sACN with `protocol`. `chan.dmx_in` produces `count` channels (`ch1`
to `chN`). `ch1` reads slot `address` in `universe`, `ch2` reads the next slot and so on.
After slot 512, reading continues in the next universe. Set `values` to `unit` for 0 to 1
or `byte` for 0 to 255. The node updates as packets arrive.

- **Art-Net.** Configure the desk to broadcast or send directly to this computer's IP
  address. penumbra doesn't respond to Art-Net discovery polls, so you may need to enter
  the address manually. Universes start at 0.
- **sACN.** The node joins each universe's multicast group, so the desk's default
  multicast setting works. You can also send directly to this computer's IP address.
  Universes start at 1.
- **Several senders.** For sACN, only sources with the highest priority participate.
  Art-Net has no priority field. For each slot, the node takes the highest value among
  the participating sources. Sources expire after 2.5 seconds of silence for sACN or
  10 seconds for Art-Net. An sACN source can also signal that it has stopped. If all
  sources disappear, the node retains the last values and displays a warning.
- **Network settings.** Under *more*, set `interface` to the IP address of a specific
  network adapter. Leave it empty to listen on all adapters. In that case, sACN joins
  multicast groups on the system's default adapter. If joining fails because the network is
  not up yet, the node warns and tries again every second. Use `port` to override the default
  (6454 for Art-Net, 5568 for sACN).

Only one program can listen on a port. When another one (a lighting visualizer, a second
penumbra) holds it, the node shows the error and tries again every second. Windows may ask once
whether penumbra may receive from the network; allow it for private networks.

Nodes that listen on the same protocol, interface and port share the socket. Receiving needs no
DMX hardware: the Open DMX USB only sends.

## Commands

- `dmx.ports`: the serial ports, the FT232R ones (`open_dmx: true`) first.
- `dmx.status`: every output: target, writing nodes, device, open, error, frames, rates and
  timings; and every input: where it listens, reading nodes, open, error, packets taken and
  dropped, and per universe its senders.
- `dmx.config {blackout: true}` sends zeros on every output until `{blackout: false}`;
  `{enabled: false}` stops sending altogether and closes the port. Neither touches the inputs.
