# materials

Five materials made from pictures, on four shapes and a floor. Look at `/out`.

`mat.pbr` takes a picture for colour, relief, fine bumps, occlusion, glow, roughness and metal. Each
row of the network is one material. A shader on the left draws its pictures, and the wires carry
them into the material. `geo.assign_material` then puts the material on a shape.

No image files are used. The shaders in this folder draw everything.

| material | shape | pictures | what to look at |
|---|---|---|---|
| `/copper` | `/ball` | `texture`, `height_map`, `roughness_map`, `metallic_map` | bare copper beside green verdigris |
| `/gold` | `/drop` | `height_map` | the surface flows, and its outline and shadow follow |
| `/ceramic` | `/ring` | `texture`, `height_map`, `roughness_map` | shiny glaze above matte clay |
| `/crust` | `/ember` | `texture`, `height_map`, `emit_map` | light in the cracks |
| `/stone` | `/floor` | `texture`, `height_map`, `normal_map`, `occlusion_map` | slabs, their grain and dark joints |

## What the pictures do

- **Metal.** `/copper_metallic` is white on bare copper and black on the verdigris. Copper tints
  what it reflects. The verdigris shows its own colour and reflects almost nothing. Real surfaces
  are 0 or 1 here, and values between belong to the thin border.
- **Roughness.** Dark is polished, white is matte. `/ceramic_roughness` is nearly black on the
  glaze and light on the bare clay under it.
- **Height.** White stands out by `height` metres. `/flow` draws moving swells for `/gold`, so the
  surface moves too. On `/copper` the param `relief` is set to `shading`: the verdigris is
  12 mm thick at most, and light and shade are enough.
- **Normal.** `/stone_normal` adds the grain of the stone. It bends the light, and the surface
  stays where it is.
- **Occlusion.** `/stone_occlusion` keeps the light of the surroundings out of the joints. The lamp
  still reaches them.
- **Emission.** `/crust_emission` is the light in the cracks, `/cracks` times the slow noise `/heat`.
  An emission map lights only its own surface. `/ember_light`, a lamp inside the ball, throws the
  glow onto the floor.

**Light.** `/lamp` travels from side to side, because relief and gloss show best in light that
moves. `/around` lights the scene from `/studio`, a picture of a dark room with bright panels. Metal
shows its surroundings, so it is nearly black without `/studio`.

## Try

- Unwire `metallic_map` on `/copper` and turn `metallic` from 0 to 1. At 0 the copper looks like
  pink paint, at 1 like metal.
- Unwire `emit_map` on `/crust`, or `roughness_map` on `/ceramic`.
- Set `relief` on `/stone` or `/gold` to `shading` (under "more"). The surface goes back to its
  plain shape and keeps the light and shade. Watch the outline and the shadow of `/gold`.
- Wire another moving picture into `height_map` on `/gold`: a `tex.noise` with `speed` 0.4, a video
  or a simulation from the library. A picture whose left and right edges differ leaves a step at
  the back of the ball. Large, smooth pictures look grainy on polished metal, so keep them small.
- `cover` on `/patina`, `petals` on `/glaze`, `open` on `/cracks`, `rows` on `/slabs`: other patterns.
- Your own material: load its files with `tex.image_file` and wire them in place of the
  shader's pictures.

## Cost

On an RTX 3090 limited to 280 W and a Ryzen 7 5800X3D, one frame of `/out` at 1920 x 1080 costs
about 3.2 ms on the graphics card and about 1 ms on the processor. With the editor open and all
thumbnails live the processor needs about 2.5 ms.

Most pictures on the materials stand still. A still picture is prepared for the renderer once and
then costs the processor almost nothing. Only `/flow` and `/crust_emission` change in every frame. They
take about half of the processor's share.

To make it cheaper for the graphics card, set `relief` to `shading` on materials whose outline does
not matter, starting with `/stone`.
