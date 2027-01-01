# App icon

A sphere lit from the lower left, its soft terminator the penumbra.

- `penumbra.svg`: the sphere in a ring on a dark disc. The icon in `penumbra.exe` and the window
  icon on a dark taskbar or when the taskbar's colour is unknown.
- `penumbra-light.svg`: the sphere alone with a dark rim, the window icon on a light taskbar.
- `penumbra.icns`: `penumbra.svg` in the sizes macOS asks for (16 to 1024 px), the icon of
  `penumbra.app`.

The app reads the taskbar's colour once at start. The PNGs (256 px) and `penumbra.ico` (16 to
256 px) are rendered from the SVGs at 1024 px and scaled down; re-render them after changing
an SVG.

`penumbra.icns` is made on a Mac, in this folder. `sips` draws an SVG at the size the file
states, so the copy it reads says 1024:

```sh
set -e
tmp=$(mktemp -d)
mkdir "$tmp/penumbra.iconset"
sed 's/<svg /<svg width="1024" height="1024" /' penumbra.svg > "$tmp/penumbra.svg"
sips -s format png "$tmp/penumbra.svg" --out "$tmp/1024.png"
for n in 16 32 128 256 512; do
  sips -z $n $n "$tmp/1024.png" --out "$tmp/penumbra.iconset/icon_${n}x${n}.png"
  sips -z $((n * 2)) $((n * 2)) "$tmp/1024.png" --out "$tmp/penumbra.iconset/icon_${n}x${n}@2x.png"
done
iconutil -c icns "$tmp/penumbra.iconset" -o penumbra.icns
```
