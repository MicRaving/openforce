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
//! The **offline gate** (below) rides on the same command: the game programmes (`openforce`,
//! `openforce-sf2`) may not depend - directly or transitively, over `cargo metadata` - on the
//! setup-side fetch stack (`sf-fetch`, `sf-modrepo`) or any HTTP/TLS client crate. Their only
//! network stays the LAN UDP of `sf-net`; downloading is the setup programme's job.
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
//! `sf-mod` (WP-16, mods and content compatibility) is layer 6 (the table below): it reads
//! the VFS and the containers (`sf-io`/`sf-pack`, layer 1), the `GameData.cff` readers
//! (`sf-data`, layer 2), the ONE corpus-proven DES-family text reader (`sf-assets`, layer 2,
//! for `mod\config.des`), the Lua runtime (`sf-lua`, layer 3), the script surface
//! (`sf-script`/`sf-scriptapi`, layers 4-5) and the tuning registry (`sf-config`, layer 0),
//! and it drives them to discover mods, compose a mod database over the base and load mod
//! scripts. Everything it reads is strictly below it, and nothing below it depends on mod
//! policy. (Its prose said layer 4 until MODREPO L0 corrected it; the table always said 6.)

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
        // sf-fetch (MODREPO L1): the setup-side HTTPS transport (bounded get, resumable
        // verified download, the local test server). It depends on no internal crate, so it
        // sits at layer 0 beside sf-install; the game must never link it (the offline gate
        // below refuses `openforce`/`openforce-sf2` edges to it).
        "sf-core" | "sf-config" | "sf-fetch" => 0,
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
        // sf-modrepo (MODREPO L2): the mod repository's network half - signed index and
        // root verification, the trust store, the resolver, download orchestration over
        // sf-fetch and the transaction over sf-mod's journal. It reads sf-mod (6) and
        // sf-fetch (0), and only the setup programme, sfkit and the editor read it; the
        // game must never link it (the offline gate below refuses `openforce` edges to it).
        "sf-modrepo" => 7,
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
    check_offline(rust_root)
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

/// The game programmes the offline gate keeps network-free.
pub const OFFLINE_GAMES: [&str; 2] = ["openforce", "openforce-sf2"];

/// The crates a game programme may not depend on, directly or transitively: the setup-side
/// fetch stack and the HTTP/TLS clients it is built on. (The game's own `sf-net` LAN UDP is
/// not on this list - it is not an HTTP client and links no TLS.)
pub const OFFLINE_DENY: [&str; 8] = [
    "sf-fetch",
    "sf-modrepo",
    "ureq",
    "rustls",
    "native-tls",
    "reqwest",
    "hyper",
    "curl",
];

/// The offline gate over a `cargo metadata --format-version 1` document: from each game
/// programme, walk the *normal* dependencies (dev-dependencies cannot enter a shipped game
/// binary, exactly as the layer check above already holds; build dependencies likewise stay
/// out of the binary) and refuse any denied crate, naming the chain that reaches it.
///
/// The walk is by crate *name* over every resolved package of that name: a renamed
/// dependency (`ureq_client = { package = "ureq", .. }`) still reads `name = "ureq"` in the
/// metadata, and two versions of one crate are both walked - conservative in the safe
/// direction for a deny rule.
pub fn check_offline_metadata(metadata: &serde_json::Value) -> Result<(), String> {
    let packages = metadata
        .get("packages")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "cargo metadata has no packages array".to_string())?;
    // name -> normal dependency names, per package; and the set of names present.
    let mut deps_of: std::collections::BTreeMap<String, Vec<String>> =
        std::collections::BTreeMap::new();
    for package in packages {
        let Some(name) = package.get("name").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let mut deps: Vec<String> = Vec::new();
        if let Some(deps_array) = package
            .get("dependencies")
            .and_then(serde_json::Value::as_array)
        {
            for dep in deps_array {
                // `kind` is null for a normal dependency, "dev"/"build" for the rest; a
                // fixture may omit it, which reads as normal.
                let is_normal = matches!(dep.get("kind"), None | Some(serde_json::Value::Null));
                if is_normal {
                    if let Some(dep_name) = dep.get("name").and_then(serde_json::Value::as_str) {
                        if !deps.iter().any(|d| d == dep_name) {
                            deps.push(dep_name.to_string());
                        }
                    }
                }
            }
        }
        deps_of.entry(name.to_string()).or_default().extend(deps);
    }

    for game in OFFLINE_GAMES {
        if !deps_of.contains_key(game) {
            continue;
        }
        // Breadth-first, keeping each crate's parent so the refusal can name the chain.
        let mut parent: std::collections::BTreeMap<String, Option<String>> =
            std::collections::BTreeMap::new();
        let mut queue: std::collections::VecDeque<String> = std::collections::VecDeque::new();
        parent.insert(game.to_string(), None);
        queue.push_back(game.to_string());
        while let Some(current) = queue.pop_front() {
            if OFFLINE_DENY.contains(&current.as_str()) {
                let mut chain: Vec<String> = Vec::new();
                let mut cursor: Option<String> = Some(current.clone());
                while let Some(name) = cursor {
                    chain.push(name.clone());
                    cursor = parent.get(&name).cloned().flatten();
                }
                chain.reverse();
                return Err(format!(
                    "offline gate: {game} may not depend on '{current}' ({}); the game stays \
                     offline - no sf-fetch/sf-modrepo or HTTP/TLS client may be linked into it",
                    chain.join(" -> ")
                ));
            }
            if let Some(deps) = deps_of.get(&current).cloned() {
                for dep in deps {
                    if !parent.contains_key(&dep) {
                        parent.insert(dep.clone(), Some(current.clone()));
                        queue.push_back(dep);
                    }
                }
            }
        }
    }
    Ok(())
}

/// The offline gate for a workspace root: resolve it with `cargo metadata` (locked and
/// offline, so the gate never reaches the network or rewrites the lockfile) and check the
/// graph. A root with no workspace manifest (a scanned fixture tree) has no graph to check.
fn check_offline(rust_root: &Path) -> Result<(), String> {
    if !rust_root.join("Cargo.toml").is_file() {
        return Ok(());
    }
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".to_string());
    let output = std::process::Command::new(&cargo)
        .args(["metadata", "--format-version", "1", "--locked", "--offline"])
        .current_dir(rust_root)
        .output()
        .map_err(|e| format!("offline gate: cannot run cargo metadata: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "offline gate: cargo metadata failed: {}",
            stderr.trim()
        ));
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|e| format!("offline gate: cannot parse cargo metadata: {e}"))?;
    check_offline_metadata(&metadata)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn metadata(packages: Vec<serde_json::Value>) -> serde_json::Value {
        serde_json::json!({ "packages": packages, "workspace_members": [] })
    }

    fn package(name: &str, deps: &[(&str, &str)]) -> serde_json::Value {
        // deps are (crate name, kind) with kind "" for a normal dependency.
        let dependencies: Vec<serde_json::Value> = deps
            .iter()
            .map(|(dep, kind)| {
                if kind.is_empty() {
                    serde_json::json!({ "name": dep, "kind": null })
                } else {
                    serde_json::json!({ "name": dep, "kind": kind })
                }
            })
            .collect();
        serde_json::json!({ "name": name, "dependencies": dependencies })
    }

    #[test]
    fn offline_gate_fails_a_fixture_where_openforce_depends_on_ureq() {
        let fixture = metadata(vec![
            package("openforce", &[("ureq", "")]),
            package("ureq", &[]),
        ]);
        let err = check_offline_metadata(&fixture).unwrap_err();
        assert!(err.contains("openforce"), "{err}");
        assert!(err.contains("ureq"), "{err}");
        assert!(err.contains("openforce -> ureq"), "{err}");
    }

    #[test]
    fn offline_gate_follows_transitive_edges_and_names_the_chain() {
        let fixture = metadata(vec![
            package("openforce", &[("mid", "")]),
            package("mid", &[("ureq", "")]),
            package("ureq", &[]),
            package("openforce-sf2", &[("sf2-game", "")]),
            package("sf2-game", &[]),
        ]);
        let err = check_offline_metadata(&fixture).unwrap_err();
        assert!(err.contains("openforce -> mid -> ureq"), "{err}");
    }

    #[test]
    fn offline_gate_catches_the_sf2_game_too() {
        let fixture = metadata(vec![
            package("openforce-sf2", &[("reqwest", "")]),
            package("reqwest", &[]),
        ]);
        let err = check_offline_metadata(&fixture).unwrap_err();
        assert!(err.contains("openforce-sf2"), "{err}");
        assert!(err.contains("reqwest"), "{err}");
    }

    #[test]
    fn offline_gate_passes_the_game_as_it_is() {
        let fixture = metadata(vec![
            package("openforce", &[("sf-net", ""), ("sf-mod", "")]),
            package("sf-net", &[("sf-core", "")]),
            package("sf-mod", &[("sf-core", "")]),
            package("sf-core", &[]),
        ]);
        assert!(check_offline_metadata(&fixture).is_ok());
    }

    #[test]
    fn offline_gate_ignores_dev_and_build_dependencies() {
        // A test-only or build-time edge cannot enter the shipped game binary.
        let fixture = metadata(vec![
            package("openforce", &[("ureq", "dev"), ("curl", "build")]),
            package("ureq", &[]),
            package("curl", &[]),
        ]);
        assert!(check_offline_metadata(&fixture).is_ok());
    }
}
