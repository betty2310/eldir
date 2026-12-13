#!/usr/bin/env bash
# Makes the platform icons from docs/design/app-icon*.png (pixel art on a
# 64x64 grid, with dedicated 32x32 and 16x16 small sprites) and the Windows
# icon from docs/design/app-icon-windows*.png.
# Run it on macOS (for iconutil) with ImageMagick installed, after a change
# to the app icon, and commit the results:
#   ubloxide.icns        macOS app bundle
#   ubloxide.ico         Windows exe (crates/ubloxide/build.rs embeds it)
#   ubloxide-light.ico   Windows exe, the light icon of Settings
#   ubloxide-512.png     Linux desktop entry
#   dock-icon-light.png  the light icon in the macOS Dock (crates/ubloxide/assets)
#   app-icon-*.png       both icons in Settings (crates/ubloxide/assets)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
tmpdir="$(mktemp -d /tmp/ubloxide-icons.XXXXXX)"
design="$here/../../docs/design"
source="$design/app-icon.png"
source_32="$design/app-icon-small.png"
source_16="$design/app-icon-16.png"

# Windows shows app icons with no tile behind them, so the .ico has the
# mascot alone. All sizes use nearest-neighbor (-filter point) from the
# nearest smaller sprite: at 48, 40, 24, and 20 px some art pixels are one
# screen pixel wider than others, but a smooth filter blurs the face.
windows="$design/app-icon-windows.png"
windows_small="$design/app-icon-windows-small.png"
windows_16="$design/app-icon-windows-16.png"

frames=(
  "(" "$windows" -filter point -resize 256x256 ")"
  "(" "$windows" -filter point -resize 64x64 ")"
  "(" "$windows_small" -sample 32x32 -filter point -resize 48x48 ")"
  "(" "$windows_small" -sample 32x32 -filter point -resize 40x40 ")"
  "(" "$windows_small" -sample 32x32 ")"
  "(" "$windows_16" -filter point -resize 24x24 ")"
  "(" "$windows_16" -filter point -resize 20x20 ")"
  "(" "$windows_16" ")"
)
magick "${frames[@]}" "$here/ubloxide.ico"

# The tile of the macOS and Linux icon is 62 of the 64 art pixels. At 13x it
# is 806 px of a 1024 px canvas, near Apple's icon grid (824 px), so the
# icon has the size of the other icons in the Dock. macOS 26 and later
# shrink a full-size tile into their own mask, but macOS 11 to 15 show it
# 20% larger than the other icons.
grid="$tmpdir/grid.png"
magick "$source" -sample 64x64 -filter point -resize 832x832 \
  -background none -gravity center -extent 1024x1024 "PNG32:$grid"

# Linux desktop entry.
magick "$grid" -filter Box -resize 512x512 -strip "PNG32:$here/ubloxide-512.png"

# macOS .icns: the grid icon from 64 px up. At 16 and 32 px the downscaled
# drawing is a blur, so those sizes use the small sprites, a little larger
# than the grid. Use PNG32: so iconutil always gets 8-bit RGBA (it rejects
# indexed-palette PNGs).
iconset="$tmpdir/ubloxide.iconset"
mkdir -p "$iconset"
magick "$source_16" -strip "PNG32:$iconset/icon_16x16.png"
magick "$source_32" -strip "PNG32:$iconset/icon_16x16@2x.png"
magick "$source_32" -strip "PNG32:$iconset/icon_32x32.png"
magick "$grid" -filter Box -resize 64x64 -strip "PNG32:$iconset/icon_32x32@2x.png"
magick "$grid" -filter Box -resize 128x128 -strip "PNG32:$iconset/icon_128x128.png"
magick "$grid" -filter Box -resize 256x256 -strip "PNG32:$iconset/icon_128x128@2x.png"
magick "$grid" -filter Box -resize 256x256 -strip "PNG32:$iconset/icon_256x256.png"
magick "$grid" -filter Box -resize 512x512 -strip "PNG32:$iconset/icon_256x256@2x.png"
magick "$grid" -filter Box -resize 512x512 -strip "PNG32:$iconset/icon_512x512.png"
magick "$grid" -strip "PNG32:$iconset/icon_512x512@2x.png"

iconutil --convert icns --output "$here/ubloxide.icns" "$iconset"

# The light icon, from docs/design/app-icon*-light.png. The user picks it in
# Settings, and the app shows it while it runs (crates/ubloxide/src/app/
# app_icon.rs), so the bundle and the Linux package keep the dark one.
light="$design/app-icon-light.png"
light_32="$design/app-icon-small-light.png"
light_16="$design/app-icon-16-light.png"
assets="$here/../../crates/ubloxide/assets"

# Windows: the mascot on the light tile, at the sizes of the .ico above. It
# is icon resource 2 of the exe (packaging/windows/ubloxide.rc).
frames=(
  "(" "$light" -filter point -resize 256x256 ")"
  "(" "$light" -filter point -resize 64x64 ")"
  "(" "$light_32" -filter point -resize 48x48 ")"
  "(" "$light_32" -filter point -resize 40x40 ")"
  "(" "$light_32" ")"
  "(" "$light_16" -filter point -resize 24x24 ")"
  "(" "$light_16" -filter point -resize 20x20 ")"
  "(" "$light_16" ")"
)
magick "${frames[@]}" "$here/ubloxide-light.ico"

# macOS: the Dock icon, on Apple's grid as the .icns. The Dock draws at
# most 256 pt at 2x, and a smaller file decodes faster at startup.
magick "$light" -sample 64x64 -filter point -resize 832x832 \
  -background none -gravity center -extent 1024x1024 \
  -filter Box -resize 512x512 -strip "PNG32:$assets/dock-icon-light.png"

# Both tiles at 4x for the Settings dialog. Linux window lists get the light
# one on X11.
magick "$source" -sample 64x64 -filter point -resize 256x256 -strip "PNG8:$assets/app-icon-dark.png"
magick "$light" -sample 64x64 -filter point -resize 256x256 -strip "PNG8:$assets/app-icon-light.png"

rm -rf "$tmpdir"
