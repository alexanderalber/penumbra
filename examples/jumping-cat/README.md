# jumping-cat

A cat lives on a wall of picture frames. It wanders from picture to picture by itself, for hours.
It judges the distance before a leap, pulls itself up on the high frames, washes, scratches its ear
and lies on its side for a while. A second cat passes behind a lit window as a black shape, at typed
times. Both cats are the library component [jumping_cat](../../library/README.md#jumping_cat).

Look at `/out`. Select `/jumping_cat` to change the cat.

- **Places.** `/frames` (`tex.shapes`) draws the frames. Its `table` output gives the cat one stop
  per shape. Select `/frames` and drag a shape in the viewer. The cat takes the new way at once.
- **The way.** `order` is set to `wander`: the cat goes on to a near picture it has not been to
  lately. Its way repeats after about 37 minutes here. Another `seed` gives another way.
  `rest` is how long it stays at a picture. `hesitate` is the longest time it judges the distance
  before a leap.
- **`after`** says what happens after some pictures. With `leave` the cat jumps out of the picture
  and comes back at another place after `away` seconds. With `back` it never leaves.
- **`look`** picks the cat: `black_tabby`, `ginger`, `blue_tabby`, a light `silhouette`, a black
  `shadow`, a `neon` outline, a two-tone `poster` or a `flat_line` drawing. The look writes its
  colours into the params below it. Then tune any of them.
- **The cat in the window, with times.** `/window_cat` is the same component with `look` set to
  `shadow`. Its places, times and actions are in the table `/window_stops`. `at` is the arrival in
  seconds. `act` is what the cat does there, by number: 0 its own choice, 1 sit, 2 look around,
  3 wash, 4 sleep, 5 stretch, 6 look at the audience, 7 stand, 8 yawn, 9 bat with a paw, 10 lie on
  its side, 11 scratch its ear. Two of its stops lie outside the window, so it walks in and out of
  sight. `wall.wgsl` shows it only inside the pane.
- **Too little time.** A cat with times hurries first. If that is not enough, it arrives late and
  goes on from there. Turn on `guide` to see every ledge with its number, red where the cat comes
  late.

**On a wall with real pictures**

1. Point the projector at the wall. Photograph the wall from the projector's place, or show a
   camera picture behind `/frames`.
2. Draw one rectangle per picture in `/frames`. Without a camera, send `/frames` to the projector
   and drag the shapes until they lie on the pictures.
3. Send `/jumping_cat` to the projector and leave `/wall` out. Round the cat the projector shows
   black, so the pictures stay as they are.
4. Turn on `guide` for a moment. Each line must lie on the upper edge of its picture.
5. Set `size` so that the cat has the size of a real one on the wall.

**Cost.** On an RTX 3060 laptop at 1920 x 1080 the example takes about 5 ms of GPU time per frame.
The cat with fur takes 2.7 ms of that, the black one 2.1 ms.

The component's files are in `library/jumping_cat/`, copied from penumbra's library as adding it
from the add dialog does. Edit those copies to change this project only.
