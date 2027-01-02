# screens-in-a-room

Eight television sets hang in a room, at different distances and odd angles. Each one is a window
onto the same 3D scene. Look at `/out`.

On the left you see the sets from the viewer's position: the ring, the beams and the ball continue
from set to set. On the right you see the same sets from the side, and the parts no longer meet.

The room is simulated. You can try an installation here before you carry the sets.

- `/viewer` holds the position of the viewer's eyes, in metres.
- `/scene` is a component with the 3D scene: a ring, two beams and a ball. They stand behind the
  sets.
- `/tv1` to `/tv8` are the sets. Their params are the four corners of the glass. `/tv4` lies on its
  side.
- Inside a set, `screen` is a `view.screen_mapper`. It makes the camera for the viewer and these
  four corners. `render` is a `tex.render` that draws the scene with it, at 640 x 480.
- The other nodes in a set draw it in the simulated room. `screen` also gives out the glass as a
  rectangle, and `case` (`tv.wgsl`) folds a case around it. A real set does not need them.
- `/from_viewer` and `/from_side` render the room from two positions.

Try:

- Change `value0` of `/viewer`, which is left and right. The left picture stays whole, because its
  camera moves along.
- Change a corner of a set by 20 cm. The node `screen` inside warns that the corners are no
  rectangle.
- Bring the ball in front of the sets: set the second number of `translate` on `/scene/ball_at` to
  -1. Then set `in_front` to `cut` on the `screen` in `/tv5`. That set no longer shows the ball.
- Wire a model of your own into `/scene/all`.

## With real screens

1. Measure the corners of every screen and the viewer's position, and enter them.
   [Screens in a room](../../docs/mapping-without-camera.md#screens-in-a-room-a-window-for-each)
   shows how.
2. Wire the `picture` output of each set into an `out.projector` and choose the display.
3. Set `width` and `height` of each `render` to what the screen shows, in the screen's aspect ratio.
   Delete the sets you don't need.
