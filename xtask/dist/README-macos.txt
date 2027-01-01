penumbra {version} for macOS (Apple silicon)
============================================

A node-based tool for projection mapping, camera blob tracking and audio- or DMX-driven
installations. Work in progress: things change between versions, including the project format.

penumbra is developed and shown on Windows. The macOS build is new and a preview: less
tested, and without the parts listed under What you need. Please report what you find.

Starting
--------

1. Drag penumbra onto the Applications folder beside it, then eject this disk image.
2. Open penumbra from Applications. The first time, macOS blocks it: the app has no Apple
   developer certificate and Apple has not checked it (it is not notarized). Close the
   message with Done, not with Move to Trash.
3. Open System Settings > Privacy & Security, scroll down to Security and click
   Open Anyway beside the line about penumbra. Confirm, with your password if macOS asks
   for it. The button is there for about an hour after step 2. macOS asks once per version.

   On a Mac managed by a company or school this may be switched off. In Terminal the same is

       xattr -dr com.apple.quarantine /Applications/penumbra.app

4. penumbra opens a demo project. More examples, each showing one side of penumbra (feedback
   loops, sound, tracking, Python, 3D projection), are in the menu of the folder button at
   the left end of the status bar, under Examples.

The demo and the examples start over every time you open them. To keep your changes, choose
Save copy as in the same menu.

macOS asks for permission the first time penumbra listens to a microphone or another audio
input, and, from macOS 15 on, before it talks to devices on your network (Art-Net, sACN, OSC,
NDI). You can change both later in System Settings > Privacy & Security, under Microphone and
Local Network. After an update macOS may ask again.

To update, quit penumbra and drag the new version over the old one. Your projects and settings
are not in the app; penumbra keeps its own files in ~/.local/share/penumbra.

What you need
-------------

- A Mac with Apple silicon (M1 or later). There is no build for Intel Macs.
- Optional: Python 3.12 or later, only for script nodes. Everything else works without it.
  penumbra finds the Python of python.org's installer and Homebrew's by itself. For another
  one, click choose Python ... in the params of a script node. Pictures and meshes in
  scripts also need NumPy in that Python.

Not in this build yet, because they work on Windows only so far: cameras (tex.video_in,
and with it scanning and tracking from a live camera), screen capture (tex.screen_in),
Spout (out.spout, tex.spout_in), the SpaceMouse, arranging the displays and the
show-machine checks, and keeping the displays awake during a show.

Files
-----

Everything is inside the app. To look at it, right-click penumbra in Finder and choose Show
Package Contents. Change nothing in there: macOS may refuse to open a changed app. To work on
an example, open it from penumbra's menu, which makes a copy.

Contents/MacOS:

- penumbra                  the app
- libpyhost.dylib           runs Python for script nodes
- penumbra-cli              command line tool (control channel client, soak test), for use
                            from a terminal; not needed to use the app

Contents/Resources:

- docs/                     the documentation of this version: docs/penumbra.html in a
                            browser (all of it in one page; the ? on a node opens it
                            there), or the Markdown files, starting at docs/README.md.
                            It is written for Windows where it names keys and paths.
- examples/                 example projects, listed in examples/README.md
- library/                  the content library: effects for scanned objects, offered in
                            the add dialog's comp tab; library/README.md shows each
- CLAUDE.md                 how Claude Code drives the app
- THIRD-PARTY-NOTICES.html  licences of the components penumbra is built from
- LICENSE-MIT, LICENSE-APACHE

Driving penumbra from Claude Code or a script
---------------------------------------------

Everything the app does is a command on a local control channel: JSON lines over TCP on
127.0.0.1, port 9880. While penumbra runs, from a terminal:

    cd /Applications/penumbra.app/Contents/MacOS
    ./penumbra-cli ctl ping
    ./penumbra-cli ctl commands
    ./penumbra-cli ctl node.list

Details in docs/control.md. To let Claude Code work with penumbra, start it in a folder of your
own, such as your project's, not inside the app, and tell it to read

    /Applications/penumbra.app/Contents/Resources/CLAUDE.md

which points it to the same documentation.

To see penumbra's log, start it from a terminal: ./penumbra in the folder above.

Source code: https://github.com/alexanderalber/penumbra

penumbra is licensed under the MIT license or the Apache License 2.0, at your option.
