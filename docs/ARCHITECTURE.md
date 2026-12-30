# ARCHITECTURE — crates, layers, subsystems, and how the program is driven

**Status: layering reference (2026-11-19, release 0.1.3).** Section 2 is the crate map as built and
`cargo xtask layers` enforces it from `xtask/src/layers.rs`; the layer numbers there are the
authority. What the program does today is the top section of [`../CHANGELOG.md`](../CHANGELOG.md);
what is still open, in players' words, is [`MISSING.md`](MISSING.md).

---

## 1. Principles

1. **Deterministic core, best-effort shell.** The simulation is a pure, fixed-step,
   seed-driven state machine. Rendering, audio, devices, OS integration are shells around it
   that observe state and submit commands — never mutate sim state directly.
2. **Fallible everything.** Parsers, loaders and commands return `Result`; no panics in
   shipped code (the workspace denies the no-panic lints in the parser crates).
3. **Preservation-first.** Unknown bytes survive reads/writes; typed data is a view over a
   retained raw record.
4. **One command vocabulary.** UI, scripts, control channel and MCP all drive the same
   commands; nothing user-visible happens outside a command.
5. **Layered crates.** Lower layers never depend on higher ones; `cargo xtask layers`
   enforces it. This is what lets agents work in parallel.
6. **Data flows one way.** Installation → VFS → containers → database/assets → world/sim →
   presentation. The reverse channel is commands and events.

---

## 2. Workspace layout

```
Rust\
  Cargo.toml                 workspace (42 crates, 6 apps, xtask)
  xtask\                     dev automation: ci, gate, scenarios, layers, cleanroom, assets,
                             kb, evidence, corpus, heavy, rundirs, determinism, test-targets,
                             self-test
  crates\
    sf-core        L0  math (left-handed), ids/handles, time/step, RNG, error types, no-panic helpers
    sf-config      L0  the typed registry of tuning keys and the one text format they are read from
    sf-install     L0  where the player's installation is (registry, Steam libraries)
    sf-fetch       L0  the setup-side HTTPS transport (bounded get, resumable verified download, local test server); the game never links it (offline gate)
    sf-io          L1  VFS, PAK archives, ChunkFile v2/v3, zlib, encodings, byte cursors
    sf-testkit     L1  corpus access, scenario/replay types, trace diff, review tooling
    sf-pack        L1  the `.ofpak` asset archive over sf-io's readers
    sf2-pak        L1  the SF2 PAK archive reader and mount overlay (the SF2 merge)
    sf-data        L2  GameData.cff typed tables, strings/localisation, mod db
    sf-map         L2  .map reader/writer, terrain, placements, world state model
    sf-assets      L2  MSB, .msh, .bob/.bor/.bsi, .des, materials
    sf-image       L2  texture decoding (DDS/TGA) to RGBA8
    sf-audio       L2  audio decode + census (WAV/MP3); the playback front is L6
    sf2-data       L2  the SF2 `GameData.cff`: the ChunkFile v3 walk and 44 closed record layouts
    sf2-map        L2  the SF2 `.map`: container, chunk inventory, terrain, materials
    sf2-assets     L2  the SF2 figures: `.drs`/`.srrd`, meshes, skeletons, skins, `.ams`, `.ska`, assembly
    sf2-effects    L2  the SF2 effect XML: elements, tracks, keys, statics, links, the references they name
    sf-view        L2  shared vocabulary (Cell, Direction, day clock) + read-only world view traits (render/UI/AI); sf-game implements them
    sf-lua         L3  Lua 4.0 VM + stdlib + script loader
    sf2-game       L3  the SF2 world: map + database in, 100 ms tick, RNG, walk grids, path adapter
    sf-game        L3  the deterministic game world (figures, jobs, pathing, combat, buildings,
                       resources, spells, effects, visibility, weather, RTS), built from the
                       rules read off the original
    sf-save        L3  savegame read/write, preservation layer, round-trip model
    sf-convert     L3  conversion toolkit (open-format exporters)
    sf-face        L3  face rigs and lipsync tracks from head meshes and speech clips
    sf-meshhd      L3  the HD-model pipeline (subdivision) over sf-assets' readers
    sf-script      L4  the script API surface tables (names, arity from the binary)
    sf-gamesave    L4  the world ↔ savegame mapping (reads sf-game and sf-save)
    sf-ai          L4  the computer player (reads sf-game, sends it commands)
    sf-luamigrate  L4  the Lua 4.0 → 5.5 source migrator
    sf-facefit     L4  offline face-insert fitting (used by sfkit, never by the game)
    sf2-save       L5  OpenForce's own save format of the SF2 world and script host, plus the
                       computer player's seats and brain state (reads sf2-game, sf2-script, sf2-ai)
    sf-scriptapi   L5  the script API bound onto sf-game (pump, handlers, conditions)
    sf-render      L6  wgpu renderer: terrain, water, sky, objects, skinned figures, effects,
                       shadows, cloth, particles
    sf-sound       L6  mixer + 2D/3D voices + music on top of sf-audio
    sf-net         L6  the multiplayer protocol: lockstep session, lobby, LAN discovery, NAT
    sf-mod         L6  mod discovery + mount order, mod DB layering, mod script loading,
                       mod settings (native .asi plugins are never loaded - docs/MODS.md)
    sf-ui          L7  the screen framework and every screen (menu, options, HUD, dialogs,
                       inventory, character sheet, save window, editor widgets)
    sf-modrepo     L7  the mod repository's network half: signed root/index/revoked parsing and
                       verification, the trust store, the resolver, download orchestration over
                       sf-fetch, the transaction over sf-mod's journal, apply decision, rollback,
                       pin, cache collection and bundles (the game never links it)
    sf2-render     L7  the SF2 scene producer: SF2 -> OpenForce basis, ground mesh, colour map (headless)
    sf-walk        L8  the headless campaign walker and its non-cheating player
    sf2-ui         L8  SpellForce 2's screens and art over sf-ui (the SF2 branch's crate; may
                       use sf-ui and the sf2-* readers, never sf-game)
  apps\
    openforce\         the game (windowed, `--headless`, `--control <port>`, `--scenario <file>`)
    sfkit\             CLI: verify · convert · inspect · scenario · corpus · game.* commands · mcp
    editor\            the modding suite (`openforce-editor`; docs/EDITOR-GUIDE.md)
    openforce-setup\   the setup programme (install, conversion, mods, updates)
    sf2-inspect\       SF2 install inspector: mounts the PAK archives, prints a map or the DB
  docs\              the user, modder and maintainer guides
```

Layer rule: a crate may only depend on **strictly lower** layers. `sf-game` sees *interfaces* for
render (feedback events) and audio (sound cues), never the reverse. `sf-render` may read sim state
through a read-only view type. The 12 layers are `sf-core`/`sf-config`/`sf-install`/`sf-fetch` 0 →
`sf-io`/`sf-testkit`/`sf-pack`/`sf2-pak` 1  `sf-data`/`sf-map`/`sf-assets`/`sf-image`/`sf-audio`/
`sf2-data`/`sf2-map`/`sf2-assets`/`sf2-effects` 2 
`sf-lua`/`sf-game`/`sf2-game`/`sf-save`/`sf-convert`/`sf-face`/`sf-meshhd` 3  `sf-script`/`sf-gamesave`/
`sf-ai`/`sf-luamigrate`/`sf-facefit`/`sf2-script`/`sf2-ai` 4  `sf-scriptapi`/`sf2-save` 5  `sf-render`/`sf-sound`/`sf-net`/
`sf-mod` 6  `sf-ui`/`sf2-render`/`sf2-audio`/`sf-modrepo` 7  `sf-walk`/`sf2-ui` 8  the apps (incl. `openforce-sf2`, `sf2-inspect`) 9  `openforce-setup` 10  `xtask` 11.

---

## 3. Subsystem map — the original's structure, our homes

Derived from the recovered source-tree module map (the 18-subsystem census, 739 RTTI classes).
The original's names are behaviour references, not code to port.

| original area (examples) | our home | fidelity reference |
|---|---|---|
| `App\` (AppMain/AppMenu/AppScript/AppSession) | `apps\openforce` (shell, play, ingame) | app states, session lifecycle, save/load flow |
| `db\` (DbController/DbLocal) | `sf-data` | chunked DB, mod layering |
| `Utl\` (ChunkedFile, ResourceManager, ConfigFile, String, Queue, DynamicMesh) | `sf-io`, `sf-core`, `sf-assets`, `sf-config` | containers, config, resource resolution |
| `Gd\` (Figure, World, Object, Building, Resource, AI families, Formation, Jobs, InfluenceMap, pathing) | `sf-game` (`figure`, `world`, `objects`, `buildings`, `rts`, `formation`, `job`, `path`) | entity model, world, rules |
| `Gds\` (Action/Condition/Transition/Main) | `sf-game`'s script events and quest state, driven by `sf-scriptapi` | scripted state machines, quests |
| `Drw\` (Camera modes, Render, Terrain, Sky, Ocean, Lakes, Adorn, Unexplored, ObjectLibrary, ObjectElement*, BuildingObject, Illumination, Atmosphere, DebugInfo, Picking, ShadowMaps) | `sf-render` | scene composition and camera semantics |
| `Mnu\` (Base/Button/Console/Container/VisControl) | `sf-ui` | widget framework |
| `sf-ui` | `sf-ui` (53 source files: `hud`, `inventory*`, `charcreate`, `options*`, dialogs…) | screens, localisation |
| `snd\` (SndMain, SndFile; CAppSound, 2D/3D samples, streams) | `sf-sound` on `sf-audio` | playback, 3D positioning |
| `Net\` (RTS client/host, LAN sessions, transports, THQNO plugin) | `sf-net`: the lockstep session, the lobby, LAN discovery and the NAT helpers | LAN semantics; MMO absent |
| Lua + tolua++ | `sf-lua` (VM) + `sf-script` (surface tables) + `sf-scriptapi` (binding) | VM semantics + the script API surface |
| CRT/STL/boost (statically linked in the original) | Rust std + vetted crates | not reimplemented — replaced |
| Miles / Bink / DirectX 8 / DirectInput | open substitutes (§7) | not reimplemented — replaced |

The recovered API surfaces are our behaviour contracts:
- **tolua surface** — 49 classes, 443 class methods + 314 free functions; arity from wrapper
  constants; `crates/sf-script` holds the tables, `crates/sf-scriptapi` binds them onto `sf-game`.
- **figure model** — 17-block attribute table, stride `0x2B3`, `{u16 base; i16 equip; i8 buff;
  pad}` blocks; Life/Mana/Stamina carry a fourth `action` word. `sf-game`'s figure
  attributes carry exactly these semantics and the script accessors read them.
- **save/load path** — `CAppMain::Trigger → CAppMenu::Trigger → load handler → StartGame`,
  working path for game types 1/2 — our session load flow mirrors it.
- **boot** — `WinMain(‑window) → init CPU → main loop → app states → engine init (mount
  `pak\sf%d.pak`) → display` — our boot stages and log markers mirror the
  observable sequence.

---

## 4. Data flow and threading

```
[installation] → VFS (loose + PAK overlay + mods)
     ├→ sf-data:  GameData.cff → typed DB (raw records retained)
     ├→ sf-map:   .map → World (terrain, placements, state)
     ├→ sf-assets: MSB/BOB/TEX/DES → asset cache (GPU-ready on demand)
     └→ sf-lua:   scripts authorized against the API surface
                                    │
                            sf-game (fixed step, single thread)
                                    │ state + events
        ┌───────────────┬───────────┴─────────┬────────────┐
     sf-render       sf-sound              sf-ui          sf-net
     (main thread,   (audio thread,    (main thread,
      consumes view)  command queue)    commands)
```

- **Sim thread:** owns all state; steps at a fixed rate; consumes an input queue of commands
  (player intent, AI decisions, script calls, test harness).
- **Render:** reads an immutable frame snapshot; never writes sim state. UI input becomes
  commands.
- **Audio:** cue-based (play/stop/position), no sim reads.
- **Net:** delivers commands + checksums; determinism is the sync contract.

---

## 5. The command bus, control channel, MCP, and testing

- A **command** = `{ id, params, validate(state) -> Result, apply(&mut World) }`, registered in
  one catalogue. Examples: `game.new`, `map.load`, `sim.step(n)`, `camera.set`, `unit.order`,
  `spawn`, `save.write`, `save.load`, `ui.screenshot`, `state.dump`.
- **Control channel:** a live playtest session (`openforce --serve`, a loopback port) serves the
  scenario driver, and `sfkit control` reaches the same command registry, so a bug can be
  reproduced without hands.
- **MCP server:** `sfkit mcp` exposes discovery + invocation of the same commands to agents
  (screenshot, state queries, scenario control). Dev-facing; never shipped. `sfkit command list`
  prints the registry as it is today - that output, not a number in this document, is the count.
- **Event log:** structured JSONL (`boot:*`, `map:*`, `sim:*`, `script:*`, `error:*`) written
  by dev/headless builds. Normalised trace diffing compares our log with a retail trace where one
  exists.
- **Scenario runner:** a scenario = `{ seed, map, initial commands, scripted inputs, assertions,
  snapshot/hash policy }`. Runs headless in CI; replays must hash-match (same machine, same build).
- **Screenshots:** `ui.screenshot` renders a frame to PNG for review sheets.

---

## 6. The record/state model and the save contract

- World entities are **records with typed fields and a retained raw span**. On save, typed
  fields are serialised from their values; every unexplained byte region is copied from the
  raw span **verbatim**. Net effect: retail saves round-trip even where sub-layouts remain
  unknown (the layouts are re-read from the original's loader, not assumed).
- The DB (CFF) records follow the same pattern: typed view + raw bytes retained; the database
  writer (tooling/editor) preserves unmodelled bytes.
- Identity: stable u32 ids from the data (unit/item/spell ids are data, not runtime handles);
  runtime handles are generational indices, never pointers, never serialised raw.

---

## 7. Third-party substitutions (explicit, and recorded in each crate's module notes)

| original | replacement | why it is faithful |
|---|---|---|
| zlib 1.1.4 (statically linked twice) | `flate2` (miniz_oxide or zlib-rs backend) | deflate is deflate; header `78 9c` handling tested on the corpus |
| Lua 4.0 + tolua++ | our Lua 4.0 VM (`sf-lua`) + binding layer | semantics are the engine's, re-implemented; no substitute VM can promise 4.0 semantics |
| Miles Sound System (`mss32`, `Mss32.dll`) | `symphonia` (decode) + one playback backend per D7 | formats are standard; 3D model approximated and reviewed |
| Bink (`binkw32.dll`) | conversion path (transcode), or a decoder library per D7 | ownership/legal cleanliness; functionality (cutscenes) preserved |
| Direct3D 8 renderer + shader-emulation path | `wgpu` | content and camera semantics faithful; shading is recreated, not emulated |
| DirectInput 8 (`INP_*`) | `winit` input + a mapping table | key/mouse semantics preserved |
| MSVC CRT/STL/boost | Rust `std` + vetted crates | replaced, never ported |
| THQNO/MMO network layer | absent; own LAN protocol later | the MMO is gone from v1.66 by design; no compatibility claim |

Every substitution states in its module documentation what it has to reproduce and how that is
checked; nothing is silent.

---

## 8. Tooling (`xtask`, `sfkit`)

- `cargo xtask ci` - fmt · clippy (-D warnings, no-panic lints) · tests · `layers` ·
  `cleanroom` · `assets` · `test-targets` (one test binary per package); fast
  tier on every commit.
- `cargo xtask corpus [--require]` - manifest/verify the local corpora (env vars).
- `cargo xtask slot -- <command>` - run a build under one of the machine's build slots, with the
  shared sccache and `CARGO_BUILD_JOBS=4`.
- `cargo xtask self-test` — runs every gate against seeded bad input (the positive controls).
- `sfkit verify <area>` — the milestone exit commands (containers, database, maps, assets, lua,
  saves, presentation).
- `sfkit convert …` · `sfkit inspect …` · `sfkit scenario …` · `sfkit corpus manifest` ·
  `sfkit mcp`.
- `openforce --control <port>` · `--headless` · `--scenario <file>`.

---

## 9. Conventions

- Errors: one error type per crate (`thiserror`); context chains preserve *where* (file, chunk
  id, offset). User-facing messages are localised through the CFF strings where the original
  localised them.
- Logging: `tracing` with a structured JSONL sink in dev/headless; the same events feed tests.
- Naming: project types are plain Rust names; where the original name is established and
  useful (`ChunkFile`, `PakArchive`), we keep it; we do not invent "developer names" (clean-room
  rule: no decompiler identifiers).
- Dependencies: std first; each dependency justified in the commit; no `unsafe` outside audited
  FFI shims (device/audio libraries) and never in parsers.
- Format codecs live in one place per format; nothing else is allowed to touch raw bytes.

---

## 10. Performance model (budgets fixed at M12, targets stated now)

- Load: full campaign map from PAK to playable in a bounded time on reference hardware
  (target: ≤ 3 s for a 512² map with its object set; measured by the scenario harness).
- Frame: p95 ≤ 16.6 ms at 1080p for the reference scene (campaign map mid-game, N objects
  measured and stated); degrade by LOD before resolution.
- Sim: fixed step ≤ 2 ms at the reference scenario's actor count (thousands of figures);
  pathing on demand, budgeted.
- Memory: asset cache bounded; a 512² map + full DB must fit comfortably in 4 GB.
- Corpus operations (verify commands) are offline and not budgeted beyond "runs once".

---

## 11. Testing architecture

| tier | what | where |
|---|---|---|
| unit | codecs on hand-authored fixtures (original project work) | crate `tests/` |
| golden | documented samples and values read from the original's data | crate `tests/golden/` |
| census | run over the full corpus; counts + hashes frozen | `sfkit verify` |
| property/fuzz | every parser; round-trip laws | `crates/*/fuzz`, `proptest` |
| scenario | deterministic sim runs headless | `sf-testkit` |
| differential | our trace vs retail trace (where available) | `sf-testkit` |
| review | screenshots/UI sheets/human checklists | `target/review/` |
| soak | 8-hour headless run, memory/frame stability | nightly CI |
