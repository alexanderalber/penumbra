# jumping-cat

A cat lives on a wall of picture frames. It leaps from frame to frame, pulls itself up on the
high ones, sits, yawns and lies down. A second cat passes behind a lit window as a black shape.
You give the places and the times. The cat finds and animates its way by itself. Both cats are the
library component [jumping_cat](../../library/README.md#jumping_cat).

Look at `/out`. Select `/jumping_cat` to change the cat.

- **Places.** `/frames` (`tex.shapes`) draws the frames. Its `table` output gives the cat one stop
  per shape, in the order of the lines. Select `/frames` and drag a shape in the viewer. The cat
  takes the new way at once.
- **Times.** Type them into `stops` on `/jumping_cat`, one row per frame. `at` is the arrival in
  seconds. `act` is what the cat does there, by number: 0 its own choice, 1 sit, 2 look around,
  3 groom, 4 sleep, 5 stretch, 6 look at the audience, 7 stand, 8 yawn, 9 bat with a paw, 10 lie on
  its side. Without a time the cat stays about `rest` seconds and goes on.
- **Too little time.** The cat hurries first. If that is not enough, it arrives late and goes on
  from there. Turn on `guide` to see every ledge with its number, red where the cat comes late.
  The output `timetable` lists the times wanted, the arrivals and the delay.
- **`look`** picks the cat: `black_tabby`, `ginger`, `blue_tabby`, a light `silhouette`, a black
  `shadow` or a `neon` outline. The look writes its colours into the params below it. Then tune any
  of them.
- **The cat in the window.** `/window_cat` is the same component with `look` set to `shadow`. Its
  places and times are in the table `/window_stops`. Two of its stops lie outside the window, so it
  walks in and out of sight. `wall.wgsl` shows it only inside the pane.

**On a real wall.** Measure the frames, or draw them over a camera picture, as shapes in `/frames`.
Then send `/jumping_cat`'s output to the projector and leave `/wall` out. Everything round the cat
is transparent.

**Cost.** On an RTX 3060 laptop at 1920 x 1080 the example takes about 5 ms of GPU time per frame.
The cat with fur takes 2.7 ms of that, the black one 2.1 ms.

The component's files are in `library/jumping_cat/`, copied from penumbra's library as adding it
from the add dialog does. Edit those copies to change this project only.
