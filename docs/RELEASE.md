# Building and releasing OpenForce

A release is **code, converters and docs - no game data**. The player brings their own SpellForce:
Platinum Edition (v1.66) installation; the released programs only read it. What ships is the game
(`openforce`), the launcher and converter (`openforce-setup`), the modding suite
(`openforce-editor`) and the packaging text.

This page covers building those artifacts and what the release workflow does with a tag. It is
maintenance documentation: a player installs from the release page (`docs/INSTALL.md`,
`docs/USER-GUIDE.md`).

## Version

The workspace version in `Cargo.toml` is the release's version; the tag is `v` + that number, and
`CHANGELOG.md` has a section for it written for players (what is new, what came closer to the
original, what got faster, what was fixed).

## Before the tag

1. `Cargo.toml`'s `version` is the number the tag will carry.
2. `CHANGELOG.md` has its section.
3. `NOTICE` is current: the crate list comes from `cargo metadata --format-version 1 --locked`, and
   any new third-party material (a template, a font, a data set) is in it.
4. `cargo xtask ci` passes (format, lints, tests, layer and clean-room checks). When the release
   closes a batch of work, the windowed scenario suite (`cargo xtask gate`) passes too.
5. `packaging/windows/stages.json` lists the setup stages this release changed, or is empty when
   none did. The release job turns that file into the release's `stages.json` asset.

## Cutting a release

1. The tag is an **annotated** tag on `main`, named `v<major>.<minor>.<patch>`:

   ```sh
   git tag -a v0.2.0 -m "OpenForce 0.2.0"
   git push origin v0.2.0
   ```

2. The tag runs `.github/workflows/release.yml`. Three jobs build in parallel and a fourth
   attaches their artifacts to the GitHub release:

   | job | runner | artifact |
   |---|---|---|
   | `windows` | `windows-latest` | `openforce-<tag>-windows-x86_64.zip` - `openforce.exe`, `openforce-editor.exe`, `openforce-setup.exe`, `NOTICE.txt`, `LICENSE.txt`, `README.txt` (no third-party tool and no mod folder: the mod `assets/mods/restored-content` is embedded in the setup by its `build.rs` and written as one `.ofpak` by every install; Real-ESRGAN and ICT-FaceKit are downloaded by the setup from their own repositories when the player needs them); and, beside it, `openforce-<tag>-windows-x86_64-setup.exe` - the same `openforce-setup.exe` on its own (a lone setup fetches the game and the editor from the zip of its own version; its name is not the zip's, so the updater, which takes only the zip, never mistakes it for it) |
   | `linux-flatpak` | the Flatpak GitHub Actions image (`freedesktop-26.08`) | `openforce-<tag>-linux-x86_64.flatpak` (runtime `org.freedesktop.Platform`) - `openforce`, `openforce-setup`, `openforce-editor`, each with a menu entry and an icon |
   | `macos` | `macos-latest` | `openforce-<tag>-macos-universal.dmg` - three universal (`arm64` + `x86_64`) apps: `OpenForce.app`, `OpenForce Setup.app`, `OpenForce Editor.app` |

   The `release` job waits for all three, writes `stages.json` from
   `packaging/windows/stages.json` (`tools/release_stages.py`), writes `SHA256SUMS` (`sha256sum` of
   every `openforce-*` asset) and attaches everything to the GitHub release. The launcher and the
   game's background check read
   `https://api.github.com/repos/MicRaving/openforce/releases/latest`, download
   `openforce-<tag>-windows-x86_64.zip`, check its size and its line in `SHA256SUMS`, and replace the
   programs: a 12 h background check writes `updates/pending.json`, the menu shows one banner line,
   and the setup applies the update after the game and editor close. `stages.json`
   names the setup stages the release changed; the launcher lists them and downloads none of them by
   itself. Keep the asset names, `SHA256SUMS` and `stages.json` stable - the updater matches them by
   name.

**A rehearsal without publishing:** push the commit as a branch whose name has no `/` and run
   `gh workflow run release.yml --ref <branch>`. The three build jobs run and check their packages;
   the `release` job is skipped for anything but a `v*` tag. `gh run download <id>` fetches the
   artifacts.

3. Watch the run to completion (`gh run list`, `gh run watch <id>`). A failing job creates no
   release (`release` needs all three). Fix the workflow or the manifest and move the tag: delete
   the tag (`git push origin :refs/tags/vX.Y.Z`), retag the fixed commit and push it again. Only an
   annotated tag on `main` is a release.

4. Never attach game data and never write into the player's installation: the `.gitignore` and
   `cargo xtask assets` guard the repository.

## Rehearsing the Windows package locally

`cargo xtask package <out-dir>` builds the same programs as the `windows` job, packs the face
template (`ict-facekit.ofpak`, from `ICT_FACEKIT`, `../external/ICT-FaceKit`, or a clone of the
pinned commit) and lays the folder out exactly as the zip (`--no-build` reuses the release
binaries under the target dir). It also fetches the pinned Real-ESRGAN archive, verifies its
SHA-256 and lays `tools/realesrgan/` out (`target/realesrgan/<asset>` caches the download; a
maintainer's copy can be passed with `--realesrgan <zip or folder>` or `REALESRGAN_ASSET`, and
`--esrgan-only` lays out just that folder). Then
`<out-dir>\openforce-setup.exe --run --original <install> --location <dir>` installs it
(`docs/INSTALL.md`).

## Building an artifact by hand

See `packaging/README.md` for the three shapes (Windows zip, Flatpak, macOS `.app` + `.dmg`).
In short, from a clean checkout:

```sh
cargo build --release --locked -p openforce -p openforce-setup -p editor -p sfkit
```

```sh
# Flatpak (from the repository root; the manifest's source is the repo itself, so build clean):
python3 -m pip install aiohttp toml tomlkit
curl -fsSL -o /tmp/flatpak-cargo-generator.py \
  https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 /tmp/flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
flatpak-builder --user --install --force-clean build packaging/flatpak/com.openforce.OpenForce.yaml

# macOS bundle, after both architectures are built:
packaging/macos/make-app.sh 0.2.0
hdiutil create -volname OpenForce -srcfolder dist/macos -ov -format UDZO OpenForce.dmg
```

`packaging/flatpak/cargo-sources.json` is derived from `Cargo.lock` and **not committed**: it is
large, changes with every dependency bump, and the manifest refuses to build without it rather
than fetching crates inside the sandbox. The release workflow generates it before the Flatpak
build. The `macos` job fills `__VERSION__` in `packaging/macos/Info.plist` with the tag's version, so
there is one source of truth for the number.

## What a player does with a release

**Windows.** Unzip, run `openforce-setup.exe`, pick the installation the setup lists (it searches
beside itself, the settings file, the installers' registry keys and the Steam libraries), tick
what to convert and press Convert; then run `openforce.exe`. To play without any conversion, copy
`openforce.exe` into the `SpellForce Platinum` folder and run it there - the game finds the
installation beside itself. `packaging/windows/README.txt` is the same text, shipped in the zip.

**Linux (Flatpak).** `flatpak install openforce-<tag>-linux-x86_64.flatpak`, then the menu entry
**OpenForce Setup** to convert an installation and **OpenForce** to play; **OpenForce Editor** is
the third entry. The bundle asks for the home folder (Steam and the converted game folder live
there), the network (the setup's downloads) and the audio socket.

**macOS.** Open the `.dmg`, drag the three apps to Applications, right-click and Open each the
first time (ad-hoc signed, not notarised). Start **OpenForce Setup** first, then **OpenForce**.
Details for both: `docs/INSTALL.md`, "Linux and macOS".

In every case the player's own installation is only read; OpenForce's converted files go to its
own game folder (`%LOCALAPPDATA%\OpenForce\gamedata` on Windows, `~/.local/share/OpenForce/gamedata`
elsewhere, or `<exe>/gamedata` beside a portable copy; the Flatpak and the macOS apps keep their
`openforce.cfg` in the per-user `OpenForce` folder, `sf_install::state_dir`).

## Open items

* **The texture upscaler ships with the Windows zip only.** The flatpak and the macOS `.app` are
  built without `tools/realesrgan` (their jobs would fetch the same pinned archive; the setup
  falls back to its CPU Lanczos filter there and says so). `esrgan_for_platform` in
  `xtask/src/package.rs` carries the linux and macOS assets and hashes already, so a job that
  wants them only has to run `cargo xtask package <dir> --esrgan-only`.
* **`NOTICE`** lists the third-party Rust crates' licence expressions (generated from
  `cargo metadata`), the ICT-FaceKit face template (MIT) that the Windows zip carries as
  `ict-facekit.ofpak`, and SFSF (GPL-3.0), whose adapted code carries per-file attribution headers
  (`docs/ATTRIBUTION.md`). Regenerate the crate list when dependencies change. A full per-crate
  licence text collection (`cargo about`) would be better than the licence expressions and is not
  done.
