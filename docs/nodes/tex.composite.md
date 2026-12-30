## The blend modes in pictures

`op` sets how the layer (`in1`) goes onto the picture below (`in0`). With more inputs, `in2`
goes onto that result, then `in3`, and so on. `swap` exchanges the two pictures in each step.

Each row shows the picture below, the layer and the result. penumbra rendered all of them.

## Cover and cut out

These modes go by alpha. The chequered ground stands for transparent parts.

### over

The layer covers the picture below. Where the layer is transparent, the picture below shows.
Use it for titles, cut-out figures and anything with an alpha channel. For TouchDesigner's
Under, turn on `swap`.

| below (`in0`) | layer (`in1`) | `over` |
|---|---|---|
| ![a blue disc](composite/disc_blue.jpg) | ![an orange disc](composite/disc_orange.jpg) | ![The result of over](composite/over.jpg) |

### atop

The layer covers the picture below, but only where that picture is. Use it to put a texture on
a shape.

| below (`in0`) | layer (`in1`) | `atop` |
|---|---|---|
| ![a blue disc](composite/disc_blue.jpg) | ![an orange disc](composite/disc_orange.jpg) | ![The result of atop](composite/atop.jpg) |

### inside

The layer shows only where the picture below is. The picture below only gives the shape.

| below (`in0`) | layer (`in1`) | `inside` |
|---|---|---|
| ![a blue disc](composite/disc_blue.jpg) | ![an orange disc](composite/disc_orange.jpg) | ![The result of inside](composite/inside.jpg) |

### outside

The layer shows only where the picture below is not. Use it to keep an area free.

| below (`in0`) | layer (`in1`) | `outside` |
|---|---|---|
| ![a blue disc](composite/disc_blue.jpg) | ![an orange disc](composite/disc_orange.jpg) | ![The result of outside](composite/outside.jpg) |

### xor

Each picture shows only where the other is not. The overlap becomes a hole. Use it for shapes
that punch each other out and for patterns of overlapping rings or stripes.

| below (`in0`) | layer (`in1`) | `xor` |
|---|---|---|
| ![a blue disc](composite/disc_blue.jpg) | ![an orange disc](composite/disc_orange.jpg) | ![The result of xor](composite/xor.jpg) |

## Brighten

Black in the layer changes nothing. These modes suit clips on a black background.

### add

Sums both pictures, as two projectors on one wall do. Bright areas can go above 1.

| below (`in0`) | layer (`in1`) | `add` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of add](composite/add.jpg) |

### screen

Brightens like `add`, but two values between 0 and 1 never go above 1.

| below (`in0`) | layer (`in1`) | `screen` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of screen](composite/screen.jpg) |

### dodge

The layer brightens the picture below until it burns out. Black areas below stay black. Use it
for glows, flashes and sparks that take on the colour below. TouchDesigner calls it Dodge,
Photoshop Color Dodge.

| below (`in0`) | layer (`in1`) | `dodge` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of dodge](composite/dodge.jpg) |

### maximum

Keeps the higher value of each colour channel. Red and green together become yellow.

| below (`in0`) | layer (`in1`) | `maximum` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of maximum](composite/maximum.jpg) |

### lighter_color

Keeps the brighter of the two pixels as it is. No mixed colours appear, but edges are hard.

| below (`in0`) | layer (`in1`) | `lighter_color` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of lighter_color](composite/lighter_color.jpg) |

## Darken

White in the layer changes nothing.

### multiply

Darkens the picture below by the layer. Use it for shadows, masks and tints.

| below (`in0`) | layer (`in1`) | `multiply` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured spots on white](composite/spots.jpg) | ![The result of multiply](composite/multiply.jpg) |

### burn

Darkens and raises contrast and saturation. Use it for heavy shadows and scorched edges.
TouchDesigner calls it Burn Color, Photoshop Color Burn.

| below (`in0`) | layer (`in1`) | `burn` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured spots on white](composite/spots.jpg) | ![The result of burn](composite/burn.jpg) |

### minimum

Keeps the lower value of each colour channel.

| below (`in0`) | layer (`in1`) | `minimum` |
|---|---|---|
| ![a colour gradient](composite/gradient.jpg) | ![dark blots of ink on white](composite/ink.jpg) | ![The result of minimum](composite/minimum.jpg) |

### darker_color

Keeps the darker of the two pixels as it is. No mixed colours appear, but edges are hard. Use
it for a dark drawing on a light background.

| below (`in0`) | layer (`in1`) | `darker_color` |
|---|---|---|
| ![a colour gradient](composite/gradient.jpg) | ![dark blots of ink on white](composite/ink.jpg) | ![The result of darker_color](composite/darker_color.jpg) |

## Contrast

A mid grey layer changes nothing in `overlay` and `soft_light`.

### overlay

Dark parts of the picture below get darker and bright parts brighter, coloured by the layer.
For Hard Light, turn on `swap`: then the layer decides what gets darker or brighter.

| below (`in0`) | layer (`in1`) | `overlay` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![a colour gradient](composite/gradient.jpg) | ![The result of overlay](composite/overlay.jpg) |

### soft_light

A gentle `overlay`. A layer lighter than mid grey brightens, a darker one darkens. Use it to
lay grain, texture or a colour mood over a finished picture.

| below (`in0`) | layer (`in1`) | `soft_light` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![a colour gradient](composite/gradient.jpg) | ![The result of soft_light](composite/soft_light.jpg) |

### average

Half of each picture. For another ratio use `tex.cross`.

| below (`in0`) | layer (`in1`) | `average` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![a colour gradient](composite/gradient.jpg) | ![The result of average](composite/average.jpg) |

## Compare and calculate

### subtract

The picture below minus the layer. The result can go below 0. It looks black, but later nodes
calculate with the negative value. Add `tex.limit` after it to cut at 0.

| below (`in0`) | layer (`in1`) | `subtract` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of subtract](composite/subtract.jpg) |

### difference

How far the two pictures differ. Equal pictures give black. Use it to see what changed between
two frames.

| below (`in0`) | layer (`in1`) | `difference` |
|---|---|---|
| ![a colour gradient](composite/gradient.jpg) | ![a soft white disc on black](composite/mask.jpg) | ![The result of difference](composite/difference.jpg) |

### exclude

A softer `difference`. White in the layer inverts the picture below, black changes nothing. Use
a black and white layer to invert part of a picture.

| below (`in0`) | layer (`in1`) | `exclude` |
|---|---|---|
| ![a colour gradient](composite/gradient.jpg) | ![a soft white disc on black](composite/mask.jpg) | ![The result of exclude](composite/exclude.jpg) |

### divide

The picture below divided by the layer. It undoes a `multiply`. Use it to take uneven light out
of a camera picture: connect a picture of the light alone as the layer. Black in the layer
gives black.

| below (`in0`) | layer (`in1`) | `divide` |
|---|---|---|
| ![the city, unevenly lit](composite/city_uneven.jpg) | ![uneven grey light](composite/shade.jpg) | ![The result of divide](composite/divide.jpg) |

## Take over the colour

These modes split a picture into hue, saturation and brightness and take each part from one of
the two pictures.

### hue

The layer's hue, with the saturation and brightness below. Grey areas stay grey. Use it to
recolour a clip without tinting its whites.

| below (`in0`) | layer (`in1`) | `hue` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![a colour gradient](composite/gradient.jpg) | ![The result of hue](composite/hue.jpg) |

### saturation

The layer's saturation, with the hue and brightness below. A grey, black or white layer removes
the colour. Use it to show colour only in chosen places.

| below (`in0`) | layer (`in1`) | `saturation` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![coloured lights on black](composite/lights.jpg) | ![The result of saturation](composite/saturation.jpg) |

### color

The layer's hue and saturation, with the brightness below. Grey areas are tinted too. Use it to
colour a black and white picture.

| below (`in0`) | layer (`in1`) | `color` |
|---|---|---|
| ![a city at dusk](composite/city.jpg) | ![a colour gradient](composite/gradient.jpg) | ![The result of color](composite/color.jpg) |

### luminosity

The layer's brightness, with the hue and saturation below. It is `color` with the two pictures
exchanged.

| below (`in0`) | layer (`in1`) | `luminosity` |
|---|---|---|
| ![a colour gradient](composite/gradient.jpg) | ![a city at dusk](composite/city.jpg) | ![The result of luminosity](composite/luminosity.jpg) |

## Linear light and values above 1

Pictures in penumbra hold linear light, and most modes calculate with it directly.
`overlay`, `soft_light`, `dodge` and `burn` convert to sRGB values, blend and convert back. Their
formulas are made for sRGB values, where 0.5 is the grey that looks halfway between black and
white. The results match what these modes do in most image editors.

These four modes read the layer from 0 to 1. Whatever the picture below has above 1 is added
back after blending, so its highlights stay.
