# Looking around in 3D

Use **free view** to inspect geometry or a `tex.render` scene from any angle without changing
the output. The viewer has its own camera. Moving it leaves the undo history untouched.

## The viewer's modes

Geometry nodes always open in free view, with the same framing as the thumbnail.

For `tex.render`, choose a mode with the icons left of the picture.

- **picture** (the framed landscape) shows the rendered output. This is the default.
- **free** (the cube) lets you explore the scene from the viewer's camera. It starts at the
  same position as the render camera. The viewer shows the render camera in silver,
  projector lights as yellow frusta, spotlights as cones, point lights as small stars and
  directional lights as arrows.
- **steer** (the film camera) lets you move the render camera while watching the output.
  Each drag, turn of the mouse wheel or continuous push on the 3D mouse counts as one undo
  step.

To use the angle you found in free view, click the last icon, **take view**. This copies the
position, target, roll and field of view to the render camera in one undo step. For an
orthographic camera it copies `size` in place of the field of view.

Connect a `view.camera` to the `camera` input of `tex.render` before you render, steer or
use `render.frame`. For precise positioning, enter values in the parameter panel. You can't
steer a camera whose `calibration` parameter contains a `calib.solve` result because moving
the camera would invalidate the calibration.

## Orthographic cameras

Set `projection` on `view.camera` to `orthographic` for a plan or elevation view. Objects
appear the same size at any distance because the camera uses parallel rays.

Set `size` to the height you want to see, in metres. The aspect ratio determines the
width. Zooming changes `size` because moving the camera closer wouldn't make objects look
larger. Panning still uses the image height as its unit. The camera's position matters
for clipping. Objects closer than `near`, including those behind the camera, are invisible.

The panel disables `fov` in orthographic mode and `size` in perspective mode.
A `calibration` overrides `projection` and always uses perspective.

With an orthographic camera, `light.projector` projects parallel rays within a box.
Free view shows the camera's coverage as a box instead of a pyramid.

## Mouse

| Input | What it does |
|---|---|
| Left drag | Orbit the target while keeping the horizon level. |
| Middle drag, or Shift and left drag | Pan the scene in the direction of the drag. |
| Right drag, mouse wheel | Move towards or away from the target. In orthographic mode, adjust `size`. |
| Double-click | Reset free view. |

## 3D mouse

penumbra reads a 3Dconnexion SpaceNavigator directly. If the 3DxWare driver is installed,
it takes exclusive control of the device. In that case `spacenav.status` reports that
penumbra can't open it. You can unplug and reconnect the device while penumbra is running.

The 3D mouse controls the main viewer if it is in **free** or **steer** mode. Otherwise
it controls a separate viewer window in either mode. You can also use its axes and buttons
as channels via `chan.spacemouse_in` (see [Concepts](concepts.md), "Mouse and 3D mouse").
Moving the cap affects the channels and the camera at the same time.

| Cap | Camera |
|---|---|
| Push away, pull towards you | Forward, back |
| Slide sideways | Sideways |
| Lift, press | Up, down |
| Tilt forward or back | Look up or down |
| Twist | Turn left or right |
| Tilt sideways | Roll, only while the horizon is unlocked |

Press the **left button** to lock or unlock the horizon. It starts locked to prevent
accidental roll. The **right button** resets free view. Camera movement slows down as
you approach the target, making fine adjustments easier.

## Commands

- Use `ui.camera` to switch modes, set the viewer's camera, move it (`orbit`, `pan`, `dolly`,
  `travel`, `look`, `roll`) or apply the view to the render camera (`take`).
- `render.frame` fits the geometry in the frame without changing the viewing direction.
  For an orthographic camera, it adjusts `size`.
- `view.free` renders a node's free view from any camera as a PNG without the UI.
- `spacenav.status` reports device status, raw counts and processed axis values.
