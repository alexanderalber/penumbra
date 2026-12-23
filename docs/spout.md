# Spout

Spout shares uncompressed images between programs on the same Windows computer.
Both programs must use the same GPU (see [Laptops](#laptops-with-two-graphics-chips)).
The image stays on the GPU, so the transfer adds very little latency. To send images
between computers, use [NDI](ndi.md).

For example, you can stream penumbra's output through OBS with its Spout plugin, use
Resolume clips in a mapping or share images between two instances of penumbra.
TouchDesigner, Unity, Unreal, vvvv, Notch and MadMapper also support Spout.

## Sending: `out.spout`

Add `out.spout` (Tab > out > spout) and connect an image. Other programs can select
the sender by name as soon as the node processes its first frame.

- `name` identifies the sender. Leave it empty to combine `penumbra` with the node name,
  for example `penumbra spout1`. Use ASCII characters only. If the name is already in
  use, the node adds a suffix (for example, `name` becomes `name_1`) and displays a warning.
- `format` defaults to the widely supported `8bit` (BGRA). If the receiver supports
  `16bit_float`, use it for higher precision and values above 1.
- `alpha`: `straight` (most programs), `premultiplied`, or `opaque` (composited over black,
  alpha 1).

A frame is sent whenever the input changes; receivers keep showing the last one meanwhile.
The sender disappears when the node is deleted or its project closed.

## Receiving: `tex.spout_in`

Add `tex.spout_in` and choose a sender from the **...** menu next to `sender`. The
menu lists each sender's resolution and program. Leave `sender` empty to use the active
sender (the last one selected in a Spout program, or the first available sender if none
was selected). The output follows changes in the sender's resolution.

When the sender ends or crashes, the node shows an error. It continues as soon as a sender of
that name is back.

Set `alpha` to match the sender (`straight` or `premultiplied`). Choose `opaque` to
ignore an invalid or unwanted alpha channel. The feed stays live when you pause the show.

The command `spout.senders` lists all senders, including penumbra's own, and identifies
the one the node would use with an empty `sender` field.

## Colour

penumbra works in linear light with premultiplied alpha; Spout programs exchange
display-ready colour (sRGB). Both nodes convert, so a picture looks the same on both sides. A
`16bit_float` sender carries the same sRGB-encoded values, only with more precision and values
above 1 kept.

## Laptops with two graphics chips

On a laptop with an integrated chip and an NVIDIA chip, both programs must run on the NVIDIA one,
or the receiver sees black or nothing. Set it per program in the NVIDIA Control Panel (Manage 3D
settings > Program settings) or in Windows (Settings > System > Display > Graphics).

## How it works

Each sender registers a name in shared memory and shares a handle to a Direct3D 11
texture. Receivers open the handle on their own device and copy the texture.
penumbra renders with DirectX 12 and accesses the texture via Direct3D 11 on 12.
Each frame requires one copy and one conversion pass on penumbra's GPU queue.
The cook thread continues without waiting for the GPU. If a receiver holds the
texture for more than 4 ms while copying it, the sender skips that frame.
