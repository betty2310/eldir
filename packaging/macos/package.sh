#!/usr/bin/env bash
# Packs the release builds for Apple Silicon and Intel into one universal
# Eldir.app inside a disk image.
#   packaging/macos/package.sh VERSION OUT_DIR
# Build both targets first:
#   cargo build --release -p eldir --target aarch64-apple-darwin --target x86_64-apple-darwin
set -euo pipefail

version="$1"
out="$2"
root="$(cd "$(dirname "$0")/../.." && pwd)"
target="${CARGO_TARGET_DIR:-$root/target}"

stage="$(mktemp -d)"
app="$stage/Eldir.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$out"

lipo -create -output "$app/Contents/MacOS/eldir" \
  "$target/aarch64-apple-darwin/release/eldir" \
  "$target/x86_64-apple-darwin/release/eldir"
cp "$root/packaging/icons/eldir.icns" "$app/Contents/Resources/"
sed "s/@VERSION@/$version/g" "$root/packaging/macos/Info.plist" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

# An ad-hoc signature, not a Developer ID. Apple Silicon runs only signed
# code, and the signature seals Info.plist and the icon into the bundle.
codesign --force --sign - "$app"
codesign --verify --strict "$app"

# The window that opens from the disk image shows the app next to a link to
# Applications, so the user drags one onto the other. The in-app update
# mounts the image and copies Eldir.app from its top folder
# (crates/eldir/src/app/update/install.rs).
ln -s /Applications "$stage/Applications"
dmg="$out/eldir-$version-macos-universal.dmg"
hdiutil create -volname "Eldir $version" -srcfolder "$stage" -fs HFS+ -format UDZO -ov "$dmg"
rm -rf "$stage"
echo "$dmg"
