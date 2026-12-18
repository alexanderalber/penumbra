# Screen and window capture

Use `tex.screen_in` to capture a monitor or a window on this computer. For example,
you can include a browser, slide deck or video call in a projection, or display the
entire desktop. The captured image stays on the GPU at its original resolution.

Screen capture requires Windows 10 version 1903 or later. If the other program supports
[Spout](spout.md), you can also use it to capture the output without the window frame
or mouse pointer and preserve transparency.

## Capturing: `tex.screen_in`

Add a `tex.screen_in` (Tab > tex > screen_in). With the defaults it shows the primary monitor.

- `source`: `monitor` or `window`.
- `display` selects a monitor. Leave it empty for the primary monitor, enter a number
  in Windows display name order (`\\.\DISPLAY1` first), or use the same display ID as
  `out.projector`. The **...** menu lists monitor numbers, IDs and resolutions.
- `window` matches any part of a window title, ignoring case. For example, enter `notepad`
  or `firefox` to capture the frontmost matching window. The **...** menu lists open
  windows from front to back with their sizes and programs. penumbra excludes its own
  windows from this list and from window capture.
- `cursor` includes the mouse pointer. It defaults to off. Windows 10 versions before
  2004 always include the pointer.
- `border` lets Windows draw a yellow frame around the capture area. It defaults to off,
  although Windows 10 always draws the frame.

Resizing the window changes the output resolution. Minimising it stops new frames, so the
node holds the last image. If the window is already minimised when capture starts, the
node warns that it is waiting for its first frame. Restore the window to resume capture.

Windows supplies a frame only when the contents change, up to the monitor's refresh rate.
Capture continues while the show is paused.

`screen.sources` on the control channel lists the monitors and windows as the menus do.

**Avoid capturing the monitor that displays the editor.** Each redraw of the editor
produces a new frame, and updating the capture thumbnail triggers another redraw.
Capture a specific window or a different monitor to avoid this feedback loop.

## When the window or monitor goes

If you close the window or disconnect the monitor, the node displays the last frame
and a warning. It checks for the source every quarter of a second at first, then every
4 seconds. Any window with a matching title can replace the original.

If capture fails before the first frame, the node displays an error. Check that the
window title matches. Some remote desktop sessions also prevent capture.

## A web page as a picture

Open the page in a browser window and capture that window by a part of its title. Hide the
browser's toolbars (F11 or a kiosk mode) if only the page should show.

## Colour and cost

Windows supplies an 8-bit sRGB image. penumbra converts it to linear light and sets
all pixels to opaque. HDR monitors have not been tested. Each frame requires two copies
and one conversion pass on the GPU. The CPU never needs to read the pixels.
