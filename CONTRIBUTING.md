# Contributing to OpenForce

Thank you for helping. The best way to support this project is through playtesting and committing bugfixes. OpenForce reimplements SpellForce: Platinum Edition from what the
original program does. These rules keep the project free and keep it faithful.

## Ground rules

1. **No game data in the repository.** Don't commit meshes, textures, sounds, maps, scripts,
videos, saves or anything converted from them, not even in tests or screenshots. Tests read the
player's installation through `SPELLFORCE\_INSTALL` / `SPELLFORCE\_CORPUS` and skip without it.
Tools write their outputs under `target/`. `.gitignore` and `cargo xtask assets` guard this.
2. **Clean-room code.** You may study the original program, a decompilation and other open
projects to learn *what* the game does. Never copy code text or code structure: no `FUN\_`,
`param\_` or `undefined` names, no transliterated decompiler output. Write idiomatic Rust, and
record each rule you learned in plain words, with the address it came from, in the note or the
commit message that carries the change. `cargo xtask cleanroom` checks the obvious cases.
3. **Faithful rules, from the data.** Numbers come from `GameData.cff`, the shipped scripts and the
engine's rules; traces of the original only confirm them. Where we deliberately differ
(modern looks, quality-of-life), the spec says so and a setting usually switches it back.
4. **The simulation is deterministic:** a fixed tick, one seeded RNG and ordered iteration.
Rendering, audio and UI only read it and never use the sim's RNG.
5. **Licence:** contributions are GPL-3.0-or-later. Code adapted from SFSF keeps an attribution
line.

## Building and checking

```sh
cargo build --workspace
cargo xtask ci                       # fmt, clippy (-D warnings), tests, layers, clean-room, assets
cargo xtask scenarios --only <name>  # one window scenario (needs the game; see `cargo xtask scenarios --help`)
```

* Parser crates (`sf-io`, `sf-assets`, `sf-map`, `sf-data`, ...) must never panic on input: the
no-panic clippy lints (`unwrap\_used`, `expect\_used`, `indexing\_slicing`, ...) are denied there.
* Format only the crates you changed (`cargo fmt -p <crate>`).
* Window behaviour is proven by **scenarios** (`apps/openforce/scenarios/\*.scn`): scripted runs
of the real game that capture screenshots and compare them with approved references. Visual
changes need a capture placed next to the original's screenshot.

## Where things are

|path|what|
|-|-|
|`crates/`|the libraries: formats (`sf-io`, `sf-assets`, `sf-map`, `sf-data`, `sf-save`), the simulation (`sf-game`, `sf-ai`), scripts (`sf-lua`, `sf-script`, `sf-scriptapi`), presentation (`sf-render`, `sf-ui`, `sf-audio`, `sf-sound`, `sf-face`), mods (`sf-mod`, `sf-config`)|
|`apps/openforce`|the game (shipped as `openforce`)|
|`apps/openforce-setup`|the setup and converter programme|
|`apps/editor`|the modding editor|
|`apps/sfkit`|the headless tool box|
|`xtask/`|the gates (`cargo xtask ...`)|
|`docs/`|the user, modder and maintainer guides|

The changelog gives the current state, and [`docs/MISSING.md`](docs/MISSING.md) lists the open work
in players' words. Commit messages name the area they belong to.

## Reporting a bug

Please include your OS and GPU, the OpenForce version (shown in the main menu's corner), what you
expected (a screenshot of the original helps most), what happened, and the save if one shows it.
Start the game from a terminal and attach what it prints: it names the installation, the
converted folder, the mods and every stage it loads.

