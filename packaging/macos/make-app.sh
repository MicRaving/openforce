#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the three macOS bundles in `dist/macos/` - `OpenForce.app` (the game), `OpenForce
# Setup.app` and `OpenForce Editor.app` - as universal binaries from the two architectures' release
# builds (`cargo build --target aarch64-apple-darwin` and `--target x86_64-apple-darwin` first; the
# release workflow does, packaging/README.md says how to do it by hand). `dist/macos/` is what the
# disk image holds. Argument: the version (anything not starting with a digit, such as a branch
# name, means the workspace's version).
#
# Each bundle also carries the program it starts, beside its own executable, so every lookup
# "beside the exe" works wherever the player puts the bundles: the game carries the setup (its
# first start), the setup and the editor carry the game (Play). The bundles share their settings
# and the conversion through the per-user folder (`sf_install::state_dir`).
#
# The product name is OpenForce (`docs/DECISIONS.md` D1). No game data is packaged
# (`docs/DECISIONS.md` D15): the player's installation supplies everything.
set -euo pipefail

cd "$(dirname "$0")/../.."
version="${1:-}"
case "$version" in
  [0-9]*) ;;
  *) version="$(sed -n 's/^version = "\([^"]*\)".*/\1/p' Cargo.toml | head -n 1)" ;;
esac
out="dist/macos"
work="dist/macos-work"
arm="target/aarch64-apple-darwin/release"
intel="target/x86_64-apple-darwin/release"

# The editor is built as `editor` and ships as `openforce-editor`, as in the Windows zip.
for binary in openforce openforce-setup editor; do
  for dir in "$arm" "$intel"; do
    if [ ! -f "$dir/$binary" ]; then
      echo "make-app: $dir/$binary is missing; build both architectures first" >&2
      exit 1
    fi
  done
done

rm -rf "$out" "$work"
mkdir -p "$out" "$work/AppIcon.iconset"

# One universal executable per tool, so the bundles are the same on Apple silicon and Intel.
lipo -create -output "$work/openforce" "$arm/openforce" "$intel/openforce"
lipo -create -output "$work/openforce-setup" "$arm/openforce-setup" "$intel/openforce-setup"
lipo -create -output "$work/openforce-editor" "$arm/editor" "$intel/editor"

# The icon, from OpenForce's own art (packaging/icons/make_icons.py).
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" packaging/icons/openforce-1024.png \
    --out "$work/AppIcon.iconset/icon_${size}x${size}.png" >/dev/null
  sips -z "$((size * 2))" "$((size * 2))" packaging/icons/openforce-1024.png \
    --out "$work/AppIcon.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/AppIcon.iconset" -o "$work/AppIcon.icns"

# make_app NAME IDENTIFIER CATEGORY EXECUTABLE [HELPER...]
make_app() {
  local name="$1" id="$2" category="$3"
  shift 3
  local executable="$1"
  local app="$out/$name.app"
  local binary
  mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
  for binary in "$@"; do
    cp "$work/$binary" "$app/Contents/MacOS/$binary"
    chmod +x "$app/Contents/MacOS/$binary"
  done
  # The version is the one the tag carries; `sed` fills the template so there is one source.
  sed -e "s/__NAME__/${name}/g" -e "s/__ID__/${id}/g" -e "s/__CATEGORY__/${category}/g" \
    -e "s/__EXECUTABLE__/${executable}/g" -e "s/__VERSION__/${version}/g" \
    packaging/macos/Info.plist > "$app/Contents/Info.plist"
  cp "$work/AppIcon.icns" "$app/Contents/Resources/AppIcon.icns"
  cp LICENSE "$app/Contents/Resources/LICENSE.txt"
  # The usual ad-hoc signature: the bundle is not notarised, and a signed-with-nothing bundle
  # starts on the player's machine with the same right-click-open prompt as any unsigned build.
  if command -v codesign >/dev/null 2>&1; then
    codesign --force --deep --sign - "$app" || echo "make-app: codesign skipped for $name" >&2
  fi
  echo "make-app: wrote $app ($version, universal)"
}

make_app "OpenForce" com.openforce.OpenForce public.app-category.role-playing-games \
  openforce openforce-setup
make_app "OpenForce Setup" com.openforce.OpenForce.Setup public.app-category.utilities \
  openforce-setup openforce
make_app "OpenForce Editor" com.openforce.OpenForce.Editor public.app-category.developer-tools \
  openforce-editor openforce

# The drag target of the disk image.
ln -s /Applications "$out/Applications"
