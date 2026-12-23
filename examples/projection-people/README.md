# projection-people

Two people dance in front of a wall. One projector hits the people, the wall and the floor.
Put your own picture in and see how it falls on moving bodies.

Look at `/view`. The audience stands to the left of the projector. From there the lines bend
over the bodies, and each person's shadow shows on the wall beside them.

**Your own picture.** Wire it into `/content` in place of `/lines`. An image, a video or any
`tex` node works, in any size. `/content` crops it to the projector's 16:9. Set `fit` to `fit` to
see all of it.

**What the projector sees.** `/through_beamer` shows the stage from the projector's lens. There
the lines run on across the bodies almost without a bend, and no shadow shows.

**People and wall apart.** `/people_mask` is the people in white, seen from the projector.

- Wire `/on_people` into `texture` of `/projector`: only the people get light.
- Wire `/on_wall` there: the wall gets light and the people stay dark.
- Wire a second picture into `b` of `/on_people`: the people show `/content`, the wall shows the
  second picture.

`/slimmer` takes 2 pixels off the edge of the mask, so no light slips past the people onto the
wall. `/wider` adds 2 pixels for `/on_wall`. In a real room the mask comes from a depth camera;
[silhouette-wake](../silhouette-wake/README.md) explains how to get it in.

Try:

- `/lines` `lines` 30: broad stripes. `sway` and `lean` 0: plain upright lines.
- `/beamer` `position`: move the projector. A lower one throws taller shadows.
- `/eye` `position` 0, -9.5, 3: the audience at the projector. The shadows hide behind the people.
- `/ambient` `intensity` 0.2: a room that is not dark. The picture fades.
- `/matt` `color`: darker clothes and walls.

The dance is 29 seconds long and repeats. The two enter and leave at different times, so one of
them is always on stage. `time` on `/man` sets how far he is ahead.

## Credit

The people and their movements come from the
[Microsoft Rocketbox](https://github.com/microsoft/Microsoft-Rocketbox) library (avatars
`Female_Adult_12` and `Male_Adult_09`), copyright (c) 2020 Microsoft, under the MIT license in
[people-LICENSE.md](people-LICENSE.md). `woman.fbx` and `man.fbx` each join several movements and
leave out the pictures and the loose hair.
