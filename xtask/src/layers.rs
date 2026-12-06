// SPDX-License-Identifier: GPL-3.0-or-later
//! The layering gate (`AGENTS.md`, rule "Layering", `docs/ARCHITECTURE.md` §2).
//!
//! Rules: layers are `sf-core 0 → sf-{io,data,testkit} 1 → sf-{map,assets,convert,image,audio}
//! 2 → sf-{lua,game,save,convert} 3 → sf-{script,gamesave,ai} 4 → sf-scriptapi 5 →
//! sf-{render,sound,net,mod} 6 → sf-ui 7 → sf-walk 8 → apps 9 → openforce-setup 10 → xtask 11
//! (dev tooling may depend on anything below it; the setup programme drives `sfkit`'s conversion
//! library, so it sits above the tools). A crate may only depend on **strictly lower** layers;
//! same-layer or upward is a violation.
//!
//! `sf-walk` (the campaign walker and its non-cheating player, CAMPAIGN-WALK/H15) drives the
//! dialog turn machine (`sf-ui`, layer 7) and is driven by both apps (`openforce`, `sfkit`), so
//! it sits between the screen framework and the apps. The apps moved up one layer to make room.
//!
//! `sf-script` (the tolua binding layer) is layer 4: it binds the engine's script names into
//! the Lua runtime (layer 3). Because the gate is strict, the sim cannot depend on the VM and
//! the VM cannot depend on the sim; scripts reach the world through the **command** boundary
//! (`docs/ARCHITECTURE.md` §2), which is why the shared command vocabulary must live at or
//! below the game world's layer (the retired `sf-sim` is in `archive/sf-sim/`, archived, local only).
//!
//! The SF2 crates (`crates/sf2-*`) sit beside their SF1 counterparts: `sf2-pak` at layer 1 (the PAK
//! archive reader, like `sf-io`'s own readers), `sf2-data` and `sf2-map` at layer 2 (the database
//! and map readers), and `apps/sf2-inspect` at layer 9 with the other apps. When they arrive,
//! `sf2-assets` joins layer 2 and `sf2-script` (the SF2 script host) layer 4. `is_internal` accepts
//! the `sf2-` prefix for the same reason as `sf-`: a new SF2 crate without a layer row is a
//! violation, not an unknown.
//!
//!
//! `sf-mod` (WP-16, mods and content compatibility) is layer 4: it reads the VFS and the
//! containers (`sf-io`, layer 1), the `GameData.cff` readers (`sf-data`, layer 2), the ONE
//! corpus-proven DES-family text reader (`sf-assets`, layer 2, for `mod\config.des`) and the
//! Lua runtime (`sf-lua`, layer 3), and it drives them to discover mods, compose a mod database
//! over the base and load mod scripts. Everything it reads is strictly below it, and nothing
//! below it depends on mod policy.

use std::path::Path;

/// Layer of an internal crate. `None` = not an internal crate name.
///
/// `docs/ARCHITECTURE.md` §2: a crate may only depend on **strictly lower** layers, so a
/// layer-2 *decoder* (WAV/MP3 census, `symphonia`); the playback front stays layer 4, so a
pub fn layer_of(name: &str) -> Option<u8> {
    let l = match name {
        // sf-config (round 47): the typed registry of tuning keys and the one text format they are
        // read from (`docs/MODS.md` 6). No dependencies at all: the renderer, the mixer, the app and
        // sf-mod's load path all read it, so it sits below every one of them.
        "sf-core" | "sf-config" => 0,
        // sf-install (round 48): where the player's installation and OpenForce's own curated
        // game folder are. Both shipped programs (`openforce`, `openforce-setup`) ask it, and
        // nothing below it does; it reads the registry and the Steam libraries and depends on no
        // internal crate.
        "sf-install" => 0,
        // sf-pack (ASSETS-04): the game's own asset archive over sf-io's readers. It sits at
        // layer 1 because `sf-assets` reads the game folder through its `gamedata::FileSource`
        // trait: the archive plugs in as one source beside the loose folder, and the asset
        // layer names it only for that trait.
        // The SF2 PAK archive reader (the SF2 merge): the SF2 container over flate2, read by
        // `sf2-data` and `sf2-map`. Layer 1 beside `sf-io`, which the SF1 crates read.
        "sf-io" | "sf-testkit" | "sf-pack" | "sf2-pak" => 1,
        "sf-data" | "sf-map" | "sf-assets" | "sf-image" | "sf-audio" => 2,
        // The SF2 database and map readers (the SF2 merge): `sf2-data` closes the SF2
        // `GameData.cff` layouts, `sf2-map` the `.map` container and its chunks. Both read
        // `sf2-pak` (layer 1) and `sf-io`; `sf2-assets` joins them when its lane lands.
        "sf2-data" | "sf2-map" | "sf2-assets" | "sf2-effects" => 2,
        // sf-view (seam): the read-only world view and the vocabulary the renderer, the UI and the
        // AI share; implemented by sf-game (and by SpellForce 2's world).
        "sf-view" => 2,
        // sf-face (FACE-01): face rigs and lipsync tracks from head meshes (sf-assets) and
        // speech clips (sf-audio); read by the renderer and the apps.
        // sf-meshhd (ASSETS-03): the HD-model pipeline over sf-assets' readers.
        "sf-lua" | "sf-game" | "sf-save" | "sf-convert" | "sf-face" | "sf-meshhd" => 3,
        // sf2-game (SpellForce 2): the world, tick, RNG, walk grids and path adapter, built from
        // the layer-2 SF2 readers (`sf2-data`, `sf2-map`) and independent of SF1's `sf-game`.
        "sf2-game" => 3,
        // The script surface tables, then the binding onto sf-game (docs/PLAN.md B.5:
        // game <- scriptapi <- render/ui/sound <- apps).
        // The world <-> savegame mapping: reads sf-game and sf-save (both layer 3) and writes
        // neither, so it sits one layer above them (SAVE-01-T2).
        // The free game's computer player (AI-02) only reads sf-game and sends its commands.
        // The 4.0 -> 5.5 source migrator rewrites sf-lua's syntax trees (LUA-55-PLAN 6.2).
        // sf-facefit (FACE-02 G0): offline face-insert fitting over sf-face and its head
        // readers; read by sfkit's face.insert, never by the game.
        "sf-script" | "sf-gamesave" | "sf-ai" | "sf-luamigrate" | "sf-facefit" => 4,
        // sf2-script (SpellForce 2): the GDS state-machine host over sf-lua's Lua 5.0 dialect.
        // It implements the engine-side userdata GDS builds with and the evaluator that replaces
        // `CScriptMain`, and it reaches the game only through its own `ScriptWorld` trait, so it
        // sits beside the first game's script surface at layer 4.
        "sf2-script" => 4,
        // sf2-ai (SpellForce 2): the engine's computer player, a clan seat that reads the world
        // through its own `ClanView` and acts by returning `sf2-game`'s commands. Layer 4 beside
        // `sf-ai`; it never names SF1's `sf-game`.
        "sf2-ai" => 4,
        // sf2-save (SpellForce 2): OpenForce's own save format over sf2-game and sf2-script.
        "sf2-save" => 5,
        "sf-scriptapi" => 5,
        "sf-render" | "sf-sound" | "sf-net" | "sf-mod" => 6,
        // The screen framework draws through sf-render's surface and capture path, so it sits
        // one layer above it (the gate is strict: a same-layer edge is a violation).
        "sf-ui" => 7,
        // sf2-render (SpellForce 2): feeds sf-render (6) from sf2-game and the SF2 readers.
        "sf2-render" => 7,
        // sf2-audio (SpellForce 2): the sound-set readers and the volume/cross-fade tables, over
        // sf2-pak's mount; the speech, ambience, music and cast lanes play what they name, through
        // sf-sound above.
        "sf2-audio" => 7,
        // The campaign walker and its non-cheating player (CAMPAIGN-WALK, H15): it drives the
        // dialog turn machine (sf-ui, layer 7) and is driven by both apps.
        "sf-walk" => 8,
        // sf2-ui (SpellForce 2): SpellForce 2's screens and art over sf-ui (7); read by its app.
        "sf2-ui" => 8,
        // The editor (`docs/EDITOR-PLAN.md` A1): an app beside the game, consuming the public
        // crate APIs; nothing below depends on it.
        // The setup programme (round 48): finds the player's install and runs the converters the
        // command line runs, as a library (`sfkit`, `sf-install`).
        "openforce" | "sfkit" | "editor" => 9,
        // The SF2 inspector (the SF2 merge): mounts an SF2 install's PAK archives and prints a
        // map or the database chunk verdict. An app beside the others; it folds into `sfkit sf2 …`
        // later (`docs/sf2/MERGE.md`).
        "sf2-inspect" => 9,
        // The SF2 game window (M3): a `LiveApp` over sf-render with sf2-save's campaign inside.
        // It never depends on `sf-game` (below).
        "openforce-sf2" => 9,
        // The setup programme (round 48): finds the player's install and runs the converters the
        // command line runs, as a library (`sfkit`, `sf-install`). It drives a tool, so it sits
        // above the tools; nothing below depends on it.
        "openforce-setup" => 10,
        "xtask" => 11,
        _ => return None,
    };
    Some(l)
}

/// Is this an internal crate name (a `sf-*` name we do not know is a **violation** — it
/// means the surface grew without the layer map recording it).
///
/// Only `[dependencies]` are checked, deliberately: `[dev-dependencies]` cannot enter a
/// shipped binary, so a test-only edge (e.g. `sf-script` reading PAK bytes through `sf-io`)
/// cannot invert the shipped layering. The shipped graph is what the gate must hold.
pub fn is_internal(name: &str) -> bool {
    name.starts_with("sf-")
        || name.starts_with("sf2-")
        || matches!(
            name,
            "openforce" | "openforce-sf2" | "sfkit" | "editor" | "openforce-setup" | "xtask"
        )
}

pub fn internal_deps(cargo_toml: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_deps = false;
    for raw in cargo_toml.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_deps = line == "[dependencies]";
            continue;
        }
        if !in_deps || line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, _)) = line.split_once('=') {
            let name = name.trim().trim_matches('"');
            if is_internal(name) {
                out.push(name.to_string());
            }
        }
    }
    out
}

/// Check one `Cargo.toml`'s text against the layering rules.
pub fn check_manifest(crate_name: &str, cargo_toml: &str) -> Result<(), String> {
    // Forbidden edge (seam): SpellForce 2's crates read worlds through `sf-view` and never name
    // SpellForce 1's `sf-game`.
    if (crate_name.starts_with("sf2-") || crate_name == "openforce-sf2")
        && internal_deps(cargo_toml).iter().any(|d| d == "sf-game")
    {
        return Err(format!(
            "forbidden edge: {crate_name} depends on sf-game (sf2-* crates use sf-view)"
        ));
    }
    let own = layer_of(crate_name)
        .ok_or_else(|| format!("crate '{crate_name}' has no layer; add it to layer_of()"))?;
    for dep in internal_deps(cargo_toml) {
        let dep_layer = layer_of(&dep)
            .ok_or_else(|| format!("internal crate '{dep}' has no layer; add it to layer_of()"))?;
        if dep_layer >= own {
            return Err(format!(
                "layer violation: {crate_name} (layer {own}) depends on {dep} (layer {dep_layer})"
            ));
        }
    }
    Ok(())
}

/// Check every member manifest of the workspace.
pub fn check_workspace(rust_root: &Path) -> Result<(), String> {
    let mut checked = 0usize;
    for sub in ["crates", "apps", "xtask"] {
        let dir = rust_root.join(sub);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let manifest = entry.path().join("Cargo.toml");
            if !manifest.is_file() {
                continue;
            }
            let text = std::fs::read_to_string(&manifest)
                .map_err(|e| format!("read {}: {e}", manifest.display()))?;
            let name =
                crate_name_of(&text).ok_or_else(|| format!("no name in {}", manifest.display()))?;
            check_manifest(&name, &text).map_err(|e| format!("{}: {e}", manifest.display()))?;
            checked = checked.saturating_add(1);
        }
    }
    if checked == 0 {
        return Err("no member manifests found".to_string());
    }
    Ok(())
}

/// The `name = "..."` line at the top of a package manifest.
pub fn crate_name_of(cargo_toml: &str) -> Option<String> {
    let mut in_package = false;
    for raw in cargo_toml.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_package = line == "[package]";
            continue;
        }
        if in_package {
            if let Some((k, v)) = line.split_once('=') {
                if k.trim() == "name" {
                    return Some(v.trim().trim_matches('"').to_string());
                }
            }
        }
    }
    None
}
