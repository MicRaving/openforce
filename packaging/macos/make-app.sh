#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
# Build `dist/OpenForce.app`: one universal bundle from the two architectures' release builds
# (`cargo build --target aarch64-apple-darwin` and `--target x86_64-apple-darwin` first; the
# release workflow does, `readme` in packaging/README.md says how to do it by hand).
#
# The product name is OpenForce (`docs/DECISIONS.md` D1); "SpellForce" is used descriptively in
# the README only. No game data is packaged (`docs/DECISIONS.md` D15): the player's installation
# supplies everything, and the setup programme (also in the bundle) converts it.
set -euo pipefail

cd "$(dirname "$0")/../.."
version="${1:-0.1.0}"
app="dist/OpenForce.app"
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

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"

# One universal executable per tool, so the bundle is the same on Apple silicon and Intel.
lipo -create -output "$app/Contents/MacOS/openforce" "$arm/openforce" "$intel/openforce"
lipo -create -output "$app/Contents/MacOS/openforce-setup" "$arm/openforce-setup" "$intel/openforce-setup"
lipo -create -output "$app/Contents/MacOS/openforce-editor" "$arm/editor" "$intel/editor"
chmod +x "$app/Contents/MacOS/openforce" "$app/Contents/MacOS/openforce-setup" "$app/Contents/MacOS/openforce-editor"

# The version is the one the tag carries; `sed` fills the template so there is one source.
sed "s/__VERSION__/${version}/g" packaging/macos/Info.plist > "$app/Contents/Info.plist"
cp LICENSE "$app/Contents/Resources/LICENSE.txt"

# The mod that ships with the program (our own scripts and data, no game data), beside it and
# never in the player's mods folder: the setup's Mods page copies one over on Add
# (`xtask/src/package.rs`, INCLUDED_MODS).
mkdir -p "$app/Contents/Resources/mods-included"
cp -R assets/mods/restored-content "$app/Contents/Resources/mods-included/restored-content"

# The usual ad-hoc signature: the bundle is not notarised, and a signed-with-nothing bundle
# starts on the player's machine with the same right-click-open prompt as any unsigned build.
if command -v codesign >/dev/null 2>&1; then
  codesign --force --deep --sign - "$app" || echo "make-app: codesign skipped" >&2
fi

echo "make-app: wrote $app ($version, universal)"
