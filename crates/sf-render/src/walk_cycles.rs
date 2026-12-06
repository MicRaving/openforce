// SPDX-License-Identifier: GPL-3.0-or-later
//! The walk-cycle table: the ground one walk cycle of a figure library spans, in cells.
//!
//! FIG-JOB-T8: the drawing object adds up the ground the figure covers (`0x007D9BD0`, in
//! metres: a cell is 1.4) and the movie is registered with `SetWalkCycleDistance(walkcycle *
//! 1.4)` (`object/object_figure_init.lua`, `CreateMovieLib`), so the clip's phase is
//! `drawn_cells / (scale * walkcycle_cells)` — the 1.4 cancels. The walk-cycle value is
//! therefore **per figure library and per walk-group variant**: `kDrwAnimDefault` (the walk),
//! `kDrwAnimRun` (the run), `kDrwAnimWar` (the war walk: the same `run`/`runwar` clip under the
//! WAR job flag, with a cycle of its own in seven libraries), `kDrwAnimRetreat` (the low-life
//! limp), and `kDrwAnimShoulder` / `Front` / `Magic` (the carry walks).
//!
//! A walk-group variant a library does not name has no movie of its own: the engine's movie pick
//! falls back to the library's walk movie (the `kDrwAnimDefault` variant), and that movie holds the
//! walk row's rate - so the Retreat kind answers the library's **walk** cycle, not a human 1.4 (r65;
//! the data's `CreateMovieLib` registers `SetWalkCycleDistance(t.walkcycle[subkey] * 1.4)` only for
//! a walk-group variant the library names). A variant the walk group names but the `walkcycle` table
//! gives no row keeps the engine's unset default (the same function prints "MISSING WALKCYCLEDATA"
//! and registers nothing), which no trace reads. The fish carry has no key in any library and keeps
//! 1.4 (RENDER-01-22, draft).
//!
//! A set named nowhere in the table (a scene rig, or a library the unit table never reaches)
//! keeps the plain human lengths — what OpenForce played before this table existed.

use crate::figure_anim::ClipKind;

/// One library's walk-group cycles: the walk, the run, the war walk, the limp and the three
/// carry walks.
#[derive(Clone, Copy)]
struct WalkCycles {
    walk: f32,
    run: f32,
    /// `kDrwAnimWar` (`0x007DB5F0`'s walk branch, the WAR job flag): the run clip with its own
    /// cycle. Most libraries register the run's own value; a few state their own (the ghoul's
    /// 1.9 against the run's 1.6, the goblin's 2.0 against 1.2).
    war: f32,
    retreat: f32,
    shoulder: f32,
    front: f32,
    magic: f32,
}

const HUMAN_CYCLES: WalkCycles = WalkCycles {
    walk: 1.3,
    run: 2.7,
    war: 2.7,
    retreat: 1.4,
    shoulder: 1.4,
    front: 1.4,
    magic: 1.4,
};

/// A row that names only its walk, run and retreat; the war walk keeps the run's cycle (the
/// `walkcycle` tables register `kDrwAnimWar = kDrwAnimRun` in every library but the seven
/// [`wcw`] rows), and the carries keep the human 1.4.
const fn wc(walk: f32, run: f32, retreat: f32) -> WalkCycles {
    WalkCycles {
        walk,
        run,
        war: run,
        retreat,
        ..HUMAN_CYCLES
    }
}

/// A row whose war walk has a cycle of its own (`object_figure_init.lua`, the `walkcycle`
/// table's `kDrwAnimWar`).
const fn wcw(walk: f32, run: f32, war: f32, retreat: f32) -> WalkCycles {
    WalkCycles {
        walk,
        run,
        war,
        retreat,
        ..HUMAN_CYCLES
    }
}

/// A row with its own carry walks (shoulder, front, magic).
const fn wcc(
    walk: f32,
    run: f32,
    retreat: f32,
    shoulder: f32,
    front: f32,
    magic: f32,
) -> WalkCycles {
    WalkCycles {
        walk,
        run,
        war: run,
        retreat,
        shoulder,
        front,
        magic,
    }
}

/// The cycle of one walk-group variant of `set` (`object/object_figure_init.lua`). A set the
/// table does not name falls back to the [`ClipKind::cycle_cells`] constants.
fn cycles_for(set: &str) -> Option<WalkCycles> {
    Some(match set {
        // The playable races and the two hero bodies.
        "figure_human" => HUMAN_CYCLES,
        // `Movies.figure_elf_bow = Movies.figure_elf`: the archer's library is the elf's own
        // table (`object_figure_init.lua` 537), so it walks at the elf's cycles.
        "figure_elf" | "figure_elf_bow" => wcc(1.0, 3.0, 1.0, 1.2, 1.0, 1.0),
        // The dervish borrows the elf's clip names (`base_name = "figure_elf"`) but ships a
        // `walkcycle` of its own: 1.0 / 3.0, war 3.0, limp 1.0 and no carry rows (they keep 1.4).
        "figure_npc_dervish" => wc(1.0, 3.0, 1.0),
        "figure_dwarf" => wc(1.0, 2.0, 1.4),
        "figure_dwarf_demolisher" => wc(1.1, 2.0, 1.4),
        // The dwarf battlepriest and elder re-register the dwarf library
        // (`CreateMovieLib(DwarfAnims)`), so they walk at the dwarf's cycle; the item's `animset`
        // names the library's key, not its `base_name`.
        "figure_dwarf_battlepriest" | "figure_dwarf_elder" => wc(1.0, 2.0, 1.4),
        "figure_orc" => wcc(1.3, 2.2, 1.3, 1.1, 1.1, 1.1),
        "figure_orc_drummer" | "figure_orc_hornblower" => wc(1.1, 2.2, 1.1),
        "figure_darkelf" => wc(1.3, 2.2, 1.3),
        "figure_darkelf_worker" => wcc(0.8, 2.0, 0.8, 1.4, 0.7, 0.7),
        "figure_troll" => wcc(1.1, 2.2, 1.1, 1.1, 1.1, 1.4),
        "figure_hero_female" => wc(1.15, 2.8, 1.15),
        "figure_hero_male" => wc(1.55, 3.0, 1.55),
        // The creature table's units.
        "figure_npc_skerg" => wc(0.8, 2.0, 0.8),
        "figure_npc_goblin" => wcw(1.05, 1.2, 2.0, 0.7),
        "figure_npc_gargoyle_normal" => wcw(3.0, 2.7, 2.5, 3.0),
        "figure_npc_ghoul" => wcw(0.7, 1.6, 1.9, 1.0),
        "figure_npc_golem" => wc(1.5, 2.1, 0.75),
        "figure_npc_wraith" => wc(0.62, 3.2, 0.62),
        "figure_npc_skeleton" => wc(0.7, 2.5, 0.7),
        "figure_npc_succubus_normal" => wc(1.4, 2.5, 1.4),
        "figure_npc_medusa" => wc(1.4, 2.7, 1.4),
        "figure_npc_manticore" => wcw(0.7, 3.8, 4.2, 1.2),
        "figure_npc_smalldragon" => wcw(1.7, 3.9, 4.2, 1.9),
        "figure_npc_ogre" => wc(1.3, 2.1, 0.9),
        "figure_npc_beastman" => wc(1.0, 1.7, 1.0),
        "figure_npc_elemental" => wc(2.5, 5.0, 2.5),
        "figure_npc_giant" => wc(2.5, 1.8, 2.3),
        "figure_npc_minotaur" => wc(1.3, 2.5, 1.3),
        "figure_npc_zombie" => wcw(1.3, 2.0, 2.5, 1.3),
        "figure_npc_demon_lesser" => wc(1.9, 5.5, 1.6),
        "figure_npc_spectre_normal" => wc(1.0, 1.6, 0.8),
        "figure_npc_basilisk" => wc(1.4, 3.0, 0.8),
        "figure_npc_muscleman" => wc(1.3, 2.7, 1.4),
        "figure_npc_mumie" => wc(0.6, 1.4, 0.6),
        "figure_npc_gladiator" => wc(1.1, 2.2, 1.1),
        "figure_npc_sabretooth" => wc(2.0, 2.8, 2.0),
        "figure_npc_kithar" => wc(2.0, 2.8, 2.0),
        "figure_npc_toad" => wc(2.0, 2.8, 2.0),
        "figure_npc_screamer" => wc(2.0, 2.8, 2.0),
        "figure_npc_treewraith" => wc(1.5, 2.3, 1.5),
        "figure_npc_werewolf" => wc(2.0, 2.8, 2.0),
        "figure_npc_zhuul" => wc(2.0, 2.8, 2.0),
        "figure_npc_headtoucher" => wc(1.9, 2.0, 1.9),
        "figure_npc_aryn_small" => wc(2.0, 4.3, 2.0),
        "figure_npc_giantspider" => wc(1.7, 4.0, 1.7),
        "figure_npc_giantbeetle" => wc(1.2, 3.0, 1.2),
        "figure_npc_giantape" => wc(0.8, 2.8, 0.8),
        "figure_npc_reptileman" => wc(1.6, 3.5, 1.6),
        "figure_npc_saurian_undead" => wc(2.5, 3.8, 2.5),
        "figure_npc_scorpionblade" => wc(2.5, 4.0, 2.5),
        "figure_npc_mantis" => wc(1.0, 2.7, 1.0),
        "figure_npc_blade_weaver" | "figure_npc_blade_minion" => wc(1.1, 2.5, 1.1),
        "figure_npc_blade_principal" => wc(1.3, 2.0, 1.3),
        // The animals.
        "figure_animal_wolf" | "figure_animal_bear" => wc(1.0, 2.0, 1.0),
        "figure_animal_rabbit" => wc(1.5, 1.0, 1.5),
        "figure_animal_buffalo" | "figure_animal_cattle_normal" => wc(1.0, 3.0, 1.0),
        "figure_animal_deer_old" => wc(0.9, 3.7, 0.9),
        "figure_animal_deer_young" => wc(0.65, 3.0, 0.65),
        "figure_animal_moose_normal" => wc(0.9, 4.0, 0.9),
        "figure_animal_wildboar_normal" => wc(1.0, 2.0, 1.0),
        // The bosses and the titans.
        "figure_boss_bonecrusher" => wc(2.8, 3.0, 1.5),
        "figure_boss_demon" => wcw(2.4, 4.0, 2.4, 2.8),
        "figure_boss_soulforger" => wc(2.0, 5.5, 5.5),
        "figure_boss_fial_darg" => wc(3.0, 3.0, 3.0),
        "figure_boss_belial" => wc(2.0, 5.5, 2.0),
        "figure_boss_dryade" => wc(1.0, 2.7, 1.0),
        "figure_boss_giant_bronce" => wc(2.0, 5.5, 5.5),
        "figure_boss_rohan_on_saurian_undead" => wc(2.5, 3.8, 2.5),
        // The two boss libraries the first pass of this table missed, and the scenery rigs: a set
        // named nowhere falls back to the human 1.3 / 2.7, which is a third too fast for the
        // dragon's own 1.0 / 2.0.
        "figure_boss_aryn" | "figure_boss_dragon" => wc(1.0, 2.0, 1.0),
        "figure_npc_gargoyle_sitting"
        | "figure_npc_sleepingdwarf"
        | "figure_npc_sleepingelf"
        | "figure_npc_sleepinggiant" => wc(1.3, 2.5, 1.3),
        "wing_test" => wc(0.6, 1.4, 1.4),
        "figure_titan_orc" => wc(2.0, 2.8, 2.0),
        "figure_titan_troll" => wc(1.6, 2.5, 1.6),
        "figure_titan_elf" => wc(1.4, 1.8, 1.4),
        "figure_titan_darkelf" => wc(1.2, 2.3, 1.2),
        "figure_titan_human" => wc(2.5, 4.0, 2.5),
        "figure_titan_dwarf" => wc(2.0, 2.8, 2.0),
        // The siege engines and the swarm figures.
        "figure_orc_siege" => wc(1.0, 1.8, 1.0),
        "figure_human_siege_mage"
        | "figure_elf_siege"
        | "figure_dwarf_siege"
        | "figure_darkelf_siege"
        | "figure_troll_siege"
        | "figure_human_swarm_dog"
        | "figure_troll_swarm_vulture"
        | "figure_orc_swarm_wildboar"
        | "figure_dwarf_swarm_ram"
        | "figure_elf_swarm_pixie"
        | "figure_darkelf_swarm_bat" => wc(1.0, 2.0, 1.0),
        _ => return None,
    })
}

/// The cycle of one walk-group variant of `set` (`object/object_figure_init.lua`). A library whose
/// registered base name carries a `_normal` suffix (`figure_animal_cattle` registers as
/// `figure_animal_cattle_normal`) is found through it too: an item's `animset` names the set
/// without the suffix, and the clip loader already tries `<set>_normal` (`FigureModel::load`). A
/// set the table does not name falls back to the [`ClipKind::cycle_cells`] constants.
pub fn walk_cycle(set: &str, kind: ClipKind) -> f32 {
    use ClipKind::*;
    let cycles = match cycles_for(set).or_else(|| cycles_for(&format!("{set}_normal"))) {
        Some(cycles) => cycles,
        None => return kind.cycle_cells(),
    };
    match kind {
        Run => cycles.run,
        War => cycles.war,
        Retreat => cycles.retreat,
        CarryShoulder => cycles.shoulder,
        CarryFront => cycles.front,
        CarryMagic => cycles.magic,
        // No library registers a `kDrwAnimFish` row, so the fish carry plays the walk group's
        // default; the clock still uses the retreat's 1.4 for it.
        CarryFish => 1.4,
        _ => cycles.walk,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// A library's walk cycles by variant, per `Movies.<key>`.
    type Libraries = BTreeMap<String, BTreeMap<String, f32>>;

    /// The walk-cycle values each `Movies.<key>` library of `object_figure_init.lua` names, by
    /// the walk-group variant (`Default`, `Run`, `War`, ...), and the `Movies.<a> = Movies.<b>`
    /// aliases. Libraries built from a shared local table (`CreateMovieLib(DwarfAnims)`) name no
    /// block of their own and are left to the table's explicit rows.
    fn lua_libraries(text: &str) -> (Libraries, Vec<(String, String)>) {
        let mut libs = Libraries::new();
        let mut aliases = Vec::new();
        let mut current: Option<String> = None;
        let mut in_cycle = false;
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("Movies.") {
                let Some((key, value)) = rest.split_once('=') else {
                    continue;
                };
                let (key, value) = (key.trim().to_string(), value.trim());
                in_cycle = false;
                if let Some(target) = value.strip_prefix("Movies.") {
                    aliases.push((key, target.trim().to_string()));
                    current = None;
                } else if value.starts_with("CreateMovieLib") && value.contains('{') {
                    libs.entry(key.clone()).or_default();
                    current = Some(key);
                } else {
                    current = None;
                }
                continue;
            }
            let Some(key) = current.clone() else {
                continue;
            };
            if line.starts_with("walkcycle") && line.contains('{') {
                in_cycle = true;
                continue;
            }
            if in_cycle {
                if line.starts_with('}') {
                    in_cycle = false;
                    continue;
                }
                let Some((name, value)) = line.split_once('=') else {
                    continue;
                };
                let value = value.trim().trim_end_matches(',').trim();
                if let (Some(variant), Ok(cells)) =
                    (name.trim().strip_prefix("kDrwAnim"), value.parse::<f32>())
                {
                    libs.entry(key)
                        .or_default()
                        .insert(variant.to_string(), cells);
                }
            }
        }
        (libs, aliases)
    }

    /// The install's every library, alias included, walks at the cycles its own `walkcycle` names
    /// (the r64 dervish and elf-bow misses): found from the Lua, not per name.
    #[test]
    fn every_library_and_alias_of_the_figure_init_has_its_cycles() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: no SPELLFORCE_CORPUS");
            return;
        };
        let path = std::path::Path::new(&corpus)
            .parent()
            .map(|p| p.join("lua_sources/object/object_figure_init.lua"));
        let Some(text) = path.and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("skipped: no lua_sources beside the corpus");
            return;
        };
        let text = String::from_utf8_lossy(&text).into_owned();
        let (libs, aliases) = lua_libraries(&text);
        let groups = lua_walk_groups(&text);
        assert!(libs.len() > 80, "the parse found {} libraries", libs.len());
        let kind_of = |variant: &str| match variant {
            "Default" => Some(ClipKind::Walk),
            "Run" => Some(ClipKind::Run),
            "War" => Some(ClipKind::War),
            "Retreat" => Some(ClipKind::Retreat),
            "Shoulder" => Some(ClipKind::CarryShoulder),
            "Front" => Some(ClipKind::CarryFront),
            "Magic" => Some(ClipKind::CarryMagic),
            _ => None,
        };
        let mut wrong = Vec::new();
        let mut check =
            |set: &str, cycles: &BTreeMap<String, f32>, wg: Option<&BTreeMap<String, String>>| {
                for (variant, cells) in cycles {
                    let Some(kind) = kind_of(variant) else {
                        continue;
                    };
                    // A walkcycle row of a variant the walk **group** does not name is never
                    // registered (`CreateMovieLib` walks the walk group): the library's walk movie
                    // plays, so the walk row's rate is what applies (r65, e.g. `figure_orc`'s retreat
                    // row 1.1 against its walk 1.3).
                    let expect = if wg.is_some_and(|g| g.contains_key(variant)) {
                        *cells
                    } else {
                        match cycles.get("Default") {
                            Some(walk) => *walk,
                            None => continue,
                        }
                    };
                    let got = walk_cycle(set, kind);
                    if (got - expect).abs() > 1e-6 {
                        wrong.push(format!("{set} {variant}: table {got}, Lua {expect}"));
                    }
                }
            };
        for (key, cycles) in &libs {
            check(key, cycles, groups.get(key));
        }
        for (alias, target) in &aliases {
            if let Some(cycles) = libs.get(target) {
                // The alias shares the target's walk group, not one of its own.
                check(alias, cycles, groups.get(target));
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }

    #[test]
    fn the_dervish_walks_at_its_own_cycles_not_the_humans() {
        assert_eq!(walk_cycle("figure_npc_dervish", ClipKind::Walk), 1.0);
        assert_eq!(walk_cycle("figure_npc_dervish", ClipKind::Run), 3.0);
        assert_eq!(walk_cycle("figure_npc_dervish", ClipKind::Retreat), 1.0);
        assert_eq!(walk_cycle("figure_elf_bow", ClipKind::Walk), 1.0);
    }

    /// The walk-group variants each `Movies.<key>` library names (`kGdJobGroupWalk`'s keys), read
    /// like [`lua_libraries`].
    fn lua_walk_groups(text: &str) -> BTreeMap<String, BTreeMap<String, String>> {
        let mut libs: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
        let mut current: Option<String> = None;
        let mut in_walk = false;
        for line in text.lines() {
            let line = line.trim();
            if let Some(rest) = line.strip_prefix("Movies.") {
                let Some((key, value)) = rest.split_once('=') else {
                    continue;
                };
                let (key, value) = (key.trim().to_string(), value.trim());
                in_walk = false;
                current =
                    (value.starts_with("CreateMovieLib") && value.contains('{')).then_some(key);
                continue;
            }
            let Some(key) = current.clone() else {
                continue;
            };
            if line.starts_with("kGdJobGroupWalk") && line.contains('{') {
                in_walk = true;
                libs.entry(key).or_default();
                continue;
            }
            if in_walk {
                if line.starts_with('}') {
                    in_walk = false;
                    continue;
                }
                if let Some((name, value)) = line.split_once('=') {
                    libs.entry(key)
                        .or_default()
                        .insert(name.trim().to_string(), value.trim().to_string());
                }
            }
        }
        // Drop the `kDrwAnim` prefix so the variant names match [`lua_libraries`]'.
        for wg in libs.values_mut() {
            let renamed: BTreeMap<String, String> = wg
                .iter()
                .map(|(k, v)| (k.trim_start_matches("kDrwAnim").to_string(), v.clone()))
                .collect();
            *wg = renamed;
        }
        libs
    }

    /// A library whose walk group names **no** retreat clip plays the movie of its own walk
    /// variant for the low-life limp, so its cycle is that walk row - not the human 1.4. The
    /// data's `CreateMovieLib` (`object_figure_init.lua`) registers
    /// `SetWalkCycleDistance(t.walkcycle[subkey] * 1.4)` only for a walk-group variant the library
    /// names; `figure_npc_skeleton`, the wraith, the mummy, both hero bodies and most others name
    /// none, and the engine's movie lookup then falls back to the walk movie, which holds the walk
    /// row's rate (the r65 finding: their limp played at 1.4 = up to 2.3x too fast).
    #[test]
    fn a_library_without_a_retreat_clip_limps_at_its_own_walk_cycle() {
        let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS") else {
            eprintln!("skipped: no SPELLFORCE_CORPUS");
            return;
        };
        let path = std::path::Path::new(&corpus)
            .parent()
            .map(|p| p.join("lua_sources/object/object_figure_init.lua"));
        let Some(text) = path.and_then(|p| std::fs::read(p).ok()) else {
            eprintln!("skipped: no lua_sources beside the corpus");
            return;
        };
        let text = String::from_utf8_lossy(&text).into_owned();
        let (libs, aliases) = lua_libraries(&text);
        let groups = lua_walk_groups(&text);
        assert!(
            groups.len() > 80,
            "the parse found {} walk groups",
            groups.len()
        );
        let mut wrong = Vec::new();
        let mut check = |set: &str| {
            // A set the table names nowhere keeps the `ClipKind` constants for both kinds and is
            // not this rule's business.
            if cycles_for(set).is_none() && cycles_for(&format!("{set}_normal")).is_none() {
                return;
            }
            let Some(wg) = groups.get(set) else {
                return;
            };
            // Only a library that registers a walk movie at all (`kDrwAnimDefault` in its walk
            // group) has a limp: `wing_test` names no walk variants and never walks.
            if wg.contains_key("Retreat") || !wg.contains_key("Default") {
                return;
            }
            let walk = walk_cycle(set, ClipKind::Walk);
            let limp = walk_cycle(set, ClipKind::Retreat);
            if (limp - walk).abs() > 1e-6 {
                wrong.push(format!("{set}: no retreat clip, limp {limp}, walk {walk}"));
            }
        };
        for key in libs.keys() {
            check(key);
        }
        for (alias, target) in &aliases {
            if libs.contains_key(target) {
                check(alias);
            }
        }
        assert!(wrong.is_empty(), "{}", wrong.join("\n"));
    }
}
