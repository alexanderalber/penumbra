## penumbra 0.13.0

Builds for Windows x64, macOS on Apple silicon and Linux x64. Unpack one and run `penumbra.exe` on Windows or `./penumbra` on macOS and Linux. Each package contains the docs, the example projects and the content library, and a README that says what the system needs.

The macOS and Linux builds are a preview and less tested than the Windows one. They have no cameras yet (`tex.video_in`, and with it scanning and tracking from a live camera), no screen capture, no Spout and no SpaceMouse: those work on Windows only so far. The macOS build is not signed: its README says how to allow it. There is no build for Intel Macs.

This release is about shows that run for hours or days and keep going when something fails.

New since 0.12.0:

- Even motion on projectors:
  - The projectors get their picture before the editor draws its thumbnails. A busy editor delays them far less.
  - The show clock no longer gains or loses frames under load.
  - On Windows, an output follows the refresh of its own display. Before, another program in front of the editor could make the show run too fast when the displays had different refresh rates.
- Displays that come and go in show mode:
  - An output comes back by itself after its cable was pulled or its display changed resolution.
  - When the operator's display goes away, the output stays in front and the editor makes way. The editor returns with its display.
- Restarts in show mode:
  - After a crash, penumbra opens the project of the show again, with its state. Clips and their sound go on where they were.
  - A start without a ready GPU is tried again until it works.
  - A project file that cannot be read at the start is loaded as soon as it can be.
- Recording:
  - Recordings start and stop in show mode, with a button on the show screen.
  - A recording finishes its file before the disk is full.
  - After a fault it goes on in a new file.
  - Closing the console window or pressing Ctrl+C finishes the recordings first.
- Smooth motion after days: moving noise, the library and the examples no longer start to stutter. Your own shaders can use `pn_cycle` and `pn_drift` for this (`docs/shaders.md`).
- Rigid bodies: `physics.joint` ties bodies together or hangs them from a point, as a ball joint, a hinge, a rigid connection, a rope or a whole chain. Bodies go on after a restart from where they were.
- Tracking and mapping:
  - Every blob of `tex.blob_track` has an angle and the sides of its turned rectangle.
  - `tex.blob_track` can look at a projected surface under an even light, on request.
  - The library component `blob_bodies` turns tracked blobs into bodies that push others, such as notes on a wall.
  - The library component `camera_to_surface` shows a flat surface in the coordinates of the content. `scan.content_corners` finds its corners from the scans.
  - A scan warns when the camera corrects exposure or white balance by itself.
- Data from the web: `table.web` makes a table of JSON, CSV or text from a web address. The show never waits for the answer. It needs the program `curl`, which Windows brings along.
- A cat for your wall: the library component `jumping_cat` walks, leaps and climbs between places that you give it, such as picture frames or windows.
  - You can type the time of each arrival and what the cat does there. It finds its way by itself.
  - It has three coats, a silhouette and a neon outline. The example `jumping-cat` shows two cats on a wall.
- The galloping horse of the music stage (`floor_animal`) has a new body and a new gallop. Its param `pace` sets the speed: at 1 the hooves stand still on the floor, at 2 it gallops twice as fast and the hooves slip.
- Examples: `projection-people` lights two dancers and a wall separately. `simulations` holds six simulations with a dropdown.
- Devices that hang, stall or disappear no longer hold up the show or the closing of the app. This covers cameras, MIDI, DMX, Art-Net, sACN, NDI, Spout and Pro DJ Link.
- Fixed:
  - On Windows, single OSC, Art-Net, sACN and Pro DJ Link messages could get lost.
  - Two quick presses of a button, key or MIDI note could count as one.
  - A script's first call could run into its timeout while numpy was loading.
  - Copying, saving and switching projects could lose changes when a disk was full or a copy failed.

Changes that can touch your projects:

- `tex.blob_track` no longer counts almost transparent pixels as bright. Blobs on a transparent picture get a little smaller. Pictures without transparency give the same blobs as before.
- `tex.fluid` with open edges looks different: what flows in from outside is now still and clear.
- The examples `sand`, `growth`, `waves`, `reaction-diffusion`, `physarum` and `lenia` are now one example, `simulations`. The library components behind them stay.
- The switch `fresh` of the library component `physarum` is now called `morph` and means the opposite. penumbra changes it in your projects when it opens them. A switch that is bound to a channel stays as it is: turn it yourself.
- A project that already uses `floor_animal` keeps the old horse, because it has its own copy of the files. To get the new one, add the component again from the add dialog.
- You can no longer save a copy into the folders of the demo and the examples.
