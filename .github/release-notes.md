## penumbra 0.14.0

Builds for Windows x64, macOS on Apple silicon and Linux x64. On Windows and Linux, unpack the package and run `penumbra.exe` or `./penumbra`. On macOS, open the disk image and drag penumbra onto the Applications folder. Each package contains the docs, the example projects and the content library, and a README that says what the system needs.

The macOS and Linux builds are a preview and less tested than the Windows one. They have no cameras yet (`tex.video_in`, and with it scanning and tracking from a live camera), no screen capture, no Spout and no SpaceMouse: those work on Windows only so far. The macOS app is not notarized by Apple, so macOS blocks it the first time: open **System Settings > Privacy & Security** and click **Open Anyway**. There is no build for Intel Macs.

This release is about materials, picture effects and channels: much that needed a shader, a script or several nodes is now one node or one param.

New since 0.13.0:

- macOS: penumbra is now an app in a disk image. Started from Finder, it also finds the Python of Homebrew and of python.org's installer.
- Materials:
  - A height map on `mat.pbr`, `mat.phong` and `mat.constant` moves the surface, with its outlines and shadows.
  - `mat.pbr` and `mat.phong` take pictures for normal, occlusion and emission, `mat.pbr` also for roughness and metallic.
  - `blend` `add` makes a surface pure light, added to what lies behind it.
  - Each copy of a model can show its own tile of a sheet, with its own opacity and glow.
  - The example `materials` shows copper, flowing gold, glazed ceramic, a glowing crust and stone slabs.
- 3D models:
  - New shapes: cylinder, cone, torus and disc. `geo.subdivide` splits a model into smaller triangles.
  - `geo.assign_material` and `geo.transform` can work on single parts of a model by name. `geo.delete` removes parts.
- Pictures:
  - `tex.bloom` makes bright parts glow. `tex.crop` cuts out a rectangle. `tex.math` calculates every pixel with an expression.
  - `tex.blur` takes a map that says how far each part is blurred.
  - `tex.lookup` reads `.cube` files, the colour looks of grading programs.
  - `tex.composite` has ten more blend modes. Its manual page shows every mode in pictures.
  - `tex.text` has an outline, wraps lines, fits its box and can spread letters and lines.
  - `tex.ramp` moves, repeats and mirrors. `tex.tile` can fade its copies into each other. `tex.erode` and `tex.dilate` can be round.
  - `tex.limit` can bend highlights softly. `tex.level` can work on the brightness alone.
- Channels:
  - New nodes: `chan.range`, `chan.count`, `chan.switch`, `chan.analyze`, `chan.delay`, `chan.stagger` and `chan.date_time`.
  - `chan.tap_tempo` sets the tempo by hand, with buttons on its node.
  - `chan.filter` can swing like a spring, drop outliers and hold peaks.
  - `chan.lfo` can be reset, held and make pulses. `chan.integrator` has a start value and can run to and fro. `chan.noise` can be new in every frame. `chan.envelope` can wait between starts.
- Sound and MIDI:
  - `audio.compressor` turns a sound down while it or a second sound is loud, so music makes room for a voice.
  - `chan.audio_waveform` gives the samples of a sound, to draw its wave.
  - `out.midi` can send MIDI clock, so other devices follow the show's tempo.
- Editor:
  - Space plays and pauses.
  - With several nodes of one kind selected, a param is set for all of them.
  - The add dialog is smaller, keeps its size and shows the details of a type beside it.
  - A new project asks for a name and makes its folder.
- Speed: pictures on materials that stand still cost almost nothing. Waiting for small readbacks is shorter, which makes projects such as `dj-visuals` faster.
- The cat of `jumping_cat` judges its leaps, scratches its ear, walks more smoothly and has two flat styles, `poster` and `flat_line`.
- The manual is a [website](https://alber.me/penumbra/) too, and its search lists the best matches first.
- Fixed:
  - Turning show mode on saves the project first, and says when it could not.
  - Ctrl+Plus and Ctrl+Minus scaled the editor and put outputs in the wrong place.
  - `chan.from_tex` and `tex.blob_track` could keep old values for good when the GPU answered late.
  - A project that did not load could overwrite its saved node state.
  - OSC could hold up file edits and saving.
  - An expression in `pts.math` or `pts.delete` could end the app.
  - A buffer or picture refused near the limit of the video memory was not made again.
  - Dragging on the add dialog could pull off wires behind it.

Changes that can touch your projects:

- `tex.composite` with `overlay` looks different: it now blends the values as the eye sees them, as `soft_light`, `dodge` and `burn` do.
- A loop cut of a recording keeps at least half of it, unless `loop_min` says otherwise. Before, it could come out at five seconds.
- The channel `act` of `jumping_cat` says what the cat does right now, no longer what its stop asks for.
- A project that already uses `jumping_cat` keeps the old cat, because it has its own copy of the files. To get the new one, add the component again from the add dialog.
