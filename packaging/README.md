# packaging

The release shapes of OpenForce: **code, converters and docs - no game data**. The player's own
SpellForce: Platinum Edition installation supplies the data, scripts, audio and cutscenes; these
packages never contain any of it.

| folder | what | built by |
|---|---|---|
| `windows/` | the text that ships in the Windows zip | `.github/workflows/release.yml` (job `windows`) |
| `flatpak/` | the Flatpak manifest, the three desktop entries and AppStream metadata | `release.yml` (job `linux-flatpak`) |
| `macos/` | the `Info.plist` template and `make-app.sh` (three bundles) | `release.yml` (job `macos`) |
| `icons/` | the Linux and macOS icon PNGs and `make_icons.py` (the art of `assets/icon`) | by hand, committed |

The release workflow runs on a `v*` tag and attaches three artifacts to the GitHub release:

* `openforce-<tag>-windows-x86_64.zip` - `openforce.exe`, `openforce-editor.exe`,
  `openforce-setup.exe`, `LICENSE.txt`, `README.txt` (the mod that ships with the program is embedded
  in the setup, `apps/openforce-setup/build.rs`; the third-party tools are downloaded on demand);
* `openforce-<tag>-windows-x86_64-setup.exe` - the setup on its own; it fetches the game and the editor
  when the folder lacks them, from the zip of its own version (`apps/openforce-setup/src/missing.rs`);
* `openforce-<tag>-linux-x86_64.flatpak` - the game, the setup programme and the editor inside the
  `org.freedesktop.Platform` runtime, with the menu entries OpenForce, OpenForce Setup and
  OpenForce Editor;
* `openforce-<tag>-macos-universal.dmg` - three universal (`arm64` + `x86_64`) apps. Each carries the
  program it starts beside its own: `OpenForce.app` (game + setup), `OpenForce Setup.app` (setup +
  game), `OpenForce Editor.app` (editor + game).

## By hand

Windows: `cargo build --release -p openforce -p openforce-setup -p editor`, then copy the three
executables (the editor's `editor.exe` ships as `openforce-editor.exe`). macOS: `cargo build
--release -p openforce -p openforce-setup -p editor`, then copy the three executables (`editor` as
`openforce-editor`). The game binary is
installed as `openforce`.

macOS bundle (after building both architectures):

```sh
rustup target add aarch64-apple-darwin x86_64-apple-darwin
cargo build --release --locked -p openforce -p openforce-setup -p editor --target aarch64-apple-darwin
cargo build --release --locked -p openforce -p openforce-setup -p editor --target x86_64-apple-darwin
packaging/macos/make-app.sh 0.1.0
hdiutil create -volname OpenForce -srcfolder dist/macos -ov -format UDZO OpenForce.dmg
```

Flatpak (from the repository root):

```sh
python3 -m pip install --user aiohttp toml
curl -fsSL -o /tmp/flatpak-cargo-generator.py \
  https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py
python3 /tmp/flatpak-cargo-generator.py Cargo.lock -o packaging/flatpak/cargo-sources.json
flatpak-builder --user --install --force-clean build packaging/flatpak/com.openforce.OpenForce.yaml
```

`cargo-sources.json` is derived from `Cargo.lock` and deliberately not committed: it is large,
it changes with every dependency bump, and the build refuses to run without it rather than
silently fetching crates in the sandbox.

The manifest's source is the repository folder itself (`type: dir`, `path: ../..`), which
flatpak-builder copies into its build sandbox: run the build from a **clean checkout** (no
`target/`), as the release workflow does. A working tree with a full build directory would be
copied too, and the sandbox would need the space.

## What these packages need at run time

* the player's SpellForce: Platinum Edition (v1.66) installation - found by the game beside its
  own exe, in `openforce.cfg` (`Game.Install`), in the installers' registry keys, or in a Steam
  library (`sf-install` states the order);
* OpenForce's converted game folder - `%LOCALAPPDATA%\OpenForce\gamedata` on Windows,
  `$XDG_DATA_HOME/OpenForce/gamedata` (`~/.local/share/...`) elsewhere, `<exe>/gamedata` or
  `<install>/gamedata` when one exists;
* ffmpeg only while the setup converts the cutscenes (the game plays the converted pair without
  it).
