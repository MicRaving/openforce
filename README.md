# OpenForce

**A free reimplementation of *SpellForce: Platinum Edition* in Rust.**

OpenForce plays the SpellForce installation you already own: the three campaigns (*The Order of
Dawn*, *The Breath of Winter*, *Shadow of the Phoenix*), the free game and skirmishes against the
computer, with the original maps, scripts, dialogs, voices, music and cutscenes, and with saves.
The game rules, models, animations, camera paths and sound follow the original executable. The
looks can be modernised: HD textures and models, upscaled art, reworked water, sky, weather and
light, HDR output on HDR monitors. You can switch each of these back to the classic look.

OpenForce contains **no game data**. You need your own copy of SpellForce: Platinum Edition
(Steam/GOG public beta). OpenForce only reads that installation and never
writes to it.

> OpenForce is an independent fan project. It is not affiliated with THQ Nordic, Phenomic or
> Grimlore Games. "SpellForce" is a trademark of its respective holders and is named here only to say what
> OpenForce is compatible with.

## Download and install

Get the latest release from the [Releases](../../releases) page:

|platform|file|
|-|-|
|Windows 10/11 (x64, DirectX 12 GPU)|`openforce-<version>-windows-x86\_64.zip`|
|Linux (x64)|`openforce-<version>-linux-x86\_64.flatpak`|
|macOS (Apple silicon and Intel)|`openforce-<version>-macos-universal.dmg`|

**Windows**

1. Unzip the archive anywhere, for example `D:\\Games\\OpenForce`.
2. Run **`openforce-setup.exe`**. It finds your SpellForce installation by itself: it looks beside
itself, in its settings, in the installer's registry entry and in your Steam libraries. If it
doesn't, type the folder that holds `pak\\`.
3. Choose what to convert: textures (with an optional upscale x2/x4/x8), the HD
(subdivided) models, the audio (Ogg Opus) and the cutscenes (AV1). Then press **Convert**. You
can stop and resume at any time. The default set takes about 40 minutes on a modern PC.
4. Run **`openforce.exe`**.

Short on time? Copy `openforce.exe` into your SpellForce folder and run it there. It plays the
original art straight from the installation's archives. The setup only adds the converted and HD
assets.

**Linux:** `flatpak install --user openforce-<version>-linux-x86\_64.flatpak`. Run
`openforce-setup` once, then `openforce`. **macOS:** open the `.dmg` and drag *OpenForce* to
Applications. The app is ad-hoc signed, so the first time you open it, right-click it and choose
*Open*.

The [user guide](docs/USER-GUIDE.md) covers the setup options, settings, portable installs, saves,
mods and troubleshooting.

## What works

* **Campaigns:** all three are playable from the first cutscene to the extro, including the
add-on maps, the campaign map, portals and travel, quests, dialogs, cutscenes and the hero's
progression.
* **RPG and RTS play:** combat, spells, items and trade, the rune heroes, monuments, workers and the
economy, buildings, upgrades, formations, control groups, fog of war, day and night, and weather.
* **Free game and skirmish:** these run against the computer players. Their AI follows the
engine's rules and can be set to play fair (sight-limited, the default) or as the original
(map-wide knowledge).
* **Saves:** the save and load screens, quick save and quick load, and portable saves beside the
game.
* **Mods:** folder mods and packed `.ofpak` mods can override data, scripts, textures, models and
sounds. They load in a set order, and saves record which mods they were played with. See
[`docs/MODS.md`](docs/MODS.md).
* **Editor** (`openforce-editor`): a modding suite. It edits maps, units, items, spells, buildings
and factions, particles, campaigns, dialogs and quests, cinematics and scripts (as code or
blocks), and packs the result as a mod. See [`docs/EDITOR-GUIDE.md`](docs/EDITOR-GUIDE.md).
* **Multiplayer:** Implemented via the freegame but still in the early stages.

A few engine details are still being decoded.
[`docs/MISSING.md`](docs/MISSING.md) lists every gap and known bug in plain words.

## Building from source

You need Rust **1.98** or later. Windows is the primary platform; Linux and macOS build too.

```sh
cargo build --release -p openforce -p openforce-setup -p editor
cargo xtask ci          # format, lints, tests, layer and clean-room checks
```

The game binary is `openforce`, shipped under the same name. Tests that need the real game read
`SPELLFORCE\_INSTALL` (your installation) and `SPELLFORCE\_CORPUS` (an unpacked copy). They skip
when those variables are missing, so a plain `cargo test` works without the game.
[`CONTRIBUTING.md`](CONTRIBUTING.md) explains how to work on the code.

## Documentation

|document|what it is|
|-|-|
|[`docs/USER-GUIDE.md`](docs/USER-GUIDE.md)|installing, the setup, settings, saves, mods, troubleshooting|
|[`docs/MODS.md`](docs/MODS.md)|writing and packaging mods|
|[`docs/EDITOR-GUIDE.md`](docs/EDITOR-GUIDE.md)|the modding suite, screen by screen|
|[`docs/CONFIG-REFERENCE.md`](docs/CONFIG-REFERENCE.md)|every setting and tuning key|
|[`CHANGELOG.md`](CHANGELOG.md)|what changed per release|
|[`docs/MISSING.md`](docs/MISSING.md)|what is still missing or different|
|[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)|how the code is laid out|

## Licence

OpenForce is free software under the **GNU General Public License v3.0 or later** (see
[`LICENSE`](LICENSE)). Code adapted from SFSF (GPL-3.0) carries an attribution line. No
SpellForce game data is part of this repository or of any release. Third-party material that
the setup downloads on demand from its own repository (the MIT-licensed ICT-FaceKit face template,
used to fit the speaking heads, the BSD-3-Clause Real-ESRGAN upscaler and the CC-BY-4.0 LSDIR Compact
upscale model) is listed with its licence in
[`NOTICE`](NOTICE), and so are the free recordings (CC0 and CC BY 4.0) behind the extra step, house and
animal sounds, which ship with the setup.

