## penumbra 0.12.0

Builds for Windows x64, macOS on Apple silicon and Linux x64. Unpack one and run `penumbra.exe` on Windows or `./penumbra` on macOS and Linux. Each package contains the docs, the example projects and the content library, and a README that says what the system needs.

The macOS and Linux builds are a preview and less tested than the Windows one. They have no cameras yet (`tex.video_in`, and with it scanning and tracking from a live camera), no screen capture, no Spout and no SpaceMouse: those work on Windows only so far. The macOS build is not signed: its README says how to allow it. There is no build for Intel Macs.

New since 0.11.0:

- DJ gear: `chan.prolink_in` reads tempo, beat and bar from Pioneer and AlphaTheta players and mixers on the network (Pro DJ Link, `docs/dj-link.md`). It follows the tempo master or a chosen player. `prolink.simulate` stands in for real players. penumbra has not yet been tried with real DJ gear: a report of what works helps.
- New example `dj-visuals`: a synthwave show that changes every 16 bars. It takes the beat from DJ gear on the network, from a MIDI clock without it, and from the microphone without either. A status picture says where the beat comes from.
- Precision: every built-in tex node and `tex.shader` write 8-bit, 16f or 32f pictures as their `format` param asks. 16f stays the default (`docs/shaders.md`, "Precision").
- Shaders:
  - `tex.shader` writes up to four pictures from one pass (`out` to `out3`).
  - `tex.shader` can run a compute `main` that writes anywhere with `textureStore`.
  - `mat.shader` takes a material's look from a WGSL file. Every render pass follows its `pn_vertex` and `pn_surface` hooks.
  - A shader that reads several arrays by a loop counter gets a warning, since that runs slowly on Windows.
- Points: `pts.resample` spaces points evenly along lines, `pts.smooth` smooths them. The add dialog also finds them by TouchDesigner's Line Resample and Line Smooth.
- Faster on Windows: the package ships `dxcompiler.dll`, so shaders compile with DXC. The first cook of a points node takes a fraction of a second instead of up to 10 s. The warm-up at start runs on up to four threads.
- GPU time: the cook meter's popup shows the GPU time per frame and the three nodes that take most of it. `cook.profile` gives each node's GPU time as `gpu_ms`.
- Less work per frame: a `tex.switch` that skips its hidden inputs refreshes their thumbnails once a second instead of cooking them at full rate. A bypassed `tex.shader` no longer makes its readers cook again. The particles example cooks faster.
- Fixed: `chan.midi_in` notices a clock that stops or falls silent. `playing` and `clock` stayed at 1 before.

Changes that can touch your projects:

- A shader with a loop that reads several arrays by its counter can run several times slower on Windows than in 0.11.0, since shaders now compile with DXC. The node warns about it, and `docs/shaders.md` says how to avoid it. The `raymarch` example was rewritten that way.
