#!/usr/bin/env bash
# Makes the platform icons from docs/design/app-icon.png (dark, default) and
# docs/design/app-icon-light.png (light), both 1024x1024 squircle tiles.
# Run it on macOS (for iconutil) with ImageMagick installed, after a change
# to the app icon, and commit the results:
#   ubloxide.icns        macOS app bundle
#   ubloxide.ico         Windows exe (crates/ubloxide/build.rs embeds it)
#   ubloxide-light.ico   Windows exe, the light icon of Settings
#   ubloxide-512.png     Linux desktop entry
#   dock-icon-light.png  the light icon in the macOS Dock (crates/ubloxide/assets)
#   app-icon-*.png       both icons in Settings, About, and X11 (crates/ubloxide/assets)
set -euo pipefail

here="$(cd "$(dirname "$0")" && pwd)"
tmpdir="$(mktemp -d /tmp/ubloxide-icons.XXXXXX)"
trap 'rm -rf "$tmpdir"' EXIT

design="$here/../../docs/design"
assets="$here/../../crates/ubloxide/assets"
dark="$design/app-icon.png"
light="$design/app-icon-light.png"

# Places a 1024x1024 squircle tile onto Apple's 824x824-in-1024x1024 icon grid
# with a subtle macOS drop shadow so it matches other Dock icons in size and
# depth.
make_apple_grid() {
  local src="$1"
  local out="$2"
  magick "$src" -filter Lanczos -resize 824x824 \
    -background none -gravity center -extent 1024x1024 \
    "(" +clone -background black -shadow 26x14+0+12 ")" +swap \
    -background none -gravity center -layers merge +repage \
    -gravity center -extent 1024x1024 -strip "PNG32:$out"
}

# Builds a multi-size Windows .ico from a 1024x1024 squircle tile. Windows
# renders taskbar/Explorer icons directly without an extra system mask, so the
# tile fills 96% of the canvas instead of using Apple's wider Dock margin.
make_ico() {
  local src="$1"
  local out="$2"
  local padded="$tmpdir/win-$(basename "$src")"
  magick "$src" -filter Lanczos -resize 984x984 \
    -background none -gravity center -extent 1024x1024 "PNG32:$padded"
  local frames=(
    "(" "$padded" -filter Lanczos -resize 256x256 ")"
    "(" "$padded" -filter Lanczos -resize 64x64 ")"
    "(" "$padded" -filter Lanczos -resize 48x48 ")"
    "(" "$padded" -filter Lanczos -resize 40x40 ")"
    "(" "$padded" -filter Lanczos -resize 32x32 -unsharp 0x0.5+0.35+0 ")"
    "(" "$padded" -filter Lanczos -resize 24x24 -unsharp 0x0.5+0.4+0 ")"
    "(" "$padded" -filter Lanczos -resize 20x20 -unsharp 0x0.5+0.4+0 ")"
    "(" "$padded" -filter Lanczos -resize 16x16 -unsharp 0x0.5+0.45+0 ")"
  )
  magick "${frames[@]}" "$out"
}

dark_grid="$tmpdir/dark-grid.png"
light_grid="$tmpdir/light-grid.png"
make_apple_grid "$dark" "$dark_grid"
make_apple_grid "$light" "$light_grid"

# Windows .ico (dark = resource 1, light = resource 2).
make_ico "$dark" "$here/ubloxide.ico"
make_ico "$light" "$here/ubloxide-light.ico"

# Linux desktop entry.
magick "$dark_grid" -filter Lanczos -resize 512x512 -strip "PNG32:$here/ubloxide-512.png"

# macOS .icns (dark default bundle icon). Use PNG32: so iconutil always gets
# 8-bit RGBA.
iconset="$tmpdir/ubloxide.iconset"
mkdir -p "$iconset"
magick "$dark_grid" -filter Lanczos -resize 16x16   -unsharp 0x0.5+0.45+0 -strip "PNG32:$iconset/icon_16x16.png"
magick "$dark_grid" -filter Lanczos -resize 32x32   -unsharp 0x0.5+0.35+0 -strip "PNG32:$iconset/icon_16x16@2x.png"
magick "$dark_grid" -filter Lanczos -resize 32x32   -unsharp 0x0.5+0.35+0 -strip "PNG32:$iconset/icon_32x32.png"
magick "$dark_grid" -filter Lanczos -resize 64x64   -strip "PNG32:$iconset/icon_32x32@2x.png"
magick "$dark_grid" -filter Lanczos -resize 128x128 -strip "PNG32:$iconset/icon_128x128.png"
magick "$dark_grid" -filter Lanczos -resize 256x256 -strip "PNG32:$iconset/icon_128x128@2x.png"
magick "$dark_grid" -filter Lanczos -resize 256x256 -strip "PNG32:$iconset/icon_256x256.png"
magick "$dark_grid" -filter Lanczos -resize 512x512 -strip "PNG32:$iconset/icon_256x256@2x.png"
magick "$dark_grid" -filter Lanczos -resize 512x512 -strip "PNG32:$iconset/icon_512x512.png"
magick "$dark_grid" -strip "PNG32:$iconset/icon_512x512@2x.png"

iconutil --convert icns --output "$here/ubloxide.icns" "$iconset"

# macOS runtime Dock icon for Light mode (512x512 covers 256 pt @ 2x).
magick "$light_grid" -filter Lanczos -resize 512x512 -strip "PNG32:$assets/dock-icon-light.png"

# Both tiles at 256x256 RGBA for Settings, About, and Linux X11 window icons.
magick "$dark"  -filter Lanczos -resize 256x256 -strip "PNG32:$assets/app-icon-dark.png"
magick "$light" -filter Lanczos -resize 256x256 -strip "PNG32:$assets/app-icon-light.png"
