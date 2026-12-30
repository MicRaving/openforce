// SPDX-License-Identifier: GPL-3.0-or-later
//! Loading the world: the install, the catalogs, the map and the hero.

use super::*;

/// The world as the engine builds it, and what was and was not available.
pub struct LoadedWorld {
    pub world: World,
    pub notes: Vec<String>,
    /// Figures created from the map's unit placements.
    pub placed: usize,
    /// The default new-campaign avatar ([`AvatarChoice::default`]), for callers that do not run
    /// the creation screen. `None` without the unit tables.
    pub avatar: Option<Figure>,
    /// Where a new campaign puts the avatar: the nearest free standing cell to
    /// [`sf_game::campaign_start_cell`] (`World::campaign_start_place`, SCRIPT-01-14).
    /// `None` when the map names no start.
    pub start_point: Option<Cell>,
    /// The default avatar's spell bar (SPELL-01-03).
    pub avatar_spells: Vec<u16>,
}

/// What the scene draws for the world's own map-object table (SCRIPT-02-06): the `0x1D`, `0x23`
/// and `0x1E` objects, the deposits the RTS table adds, and the building table. A script's
/// `ChangeObject`/`SetObject` therefore changes what a rebuilt scene draws, and the static
/// placements of the map are not a second, divergent list.
pub(crate) fn render_placements(world: &World) -> Vec<sf_render::objects::Placement> {
    use std::collections::BTreeSet;

    use sf_render::objects::{PlacedKind, Placement};

    let mut out = Vec::new();
    let mut taken = BTreeSet::new();
    for o in world.map_objects.iter() {
        if taken.insert(o.cell) {
            out.push(Placement {
                kind: PlacedKind::Object(o.kind),
                cell: o.cell,
                angle: o.angle,
                adorn: None,
            });
        }
    }
    for o in world.rts.objects.resources.values() {
        if taken.insert(o.cell) {
            out.push(Placement {
                kind: PlacedKind::Object(o.kind),
                cell: o.cell,
                angle: o.angle,
                adorn: None,
            });
        }
    }
    for (index, b) in world.buildings.iter() {
        let record = world.rts.records.get(&index);
        // A player's building, finished or not, is drawn by its construction alone
        // (`Game::draw_new_buildings`, RTS-01-22): placed here as well, it stood in the scene
        // twice from the load on, and a site's finished body stood over it.
        if record.is_some_and(|r| r.owner != 0) {
            continue;
        }
        out.push(Placement {
            kind: PlacedKind::Building(b.kind),
            cell: b.cell,
            angle: record.map_or(0, |r| r.angle),
            adorn: None,
        });
    }
    out
}

/// The install (the tree with `pak/` and `data/`): `--install DIR`, then the shipped search
/// ([`crate::install`]): the exe's own folder (a drop-in), the settings file's `Game.Install`,
/// the installers' registry keys and the Steam libraries (`docs/DECISIONS.md` D15). A tooling run
/// that names a map inside the corpus still finds the `gamefiles_shard` beside it.
pub fn find_install(map: &Path, flag: Option<&str>) -> Option<PathBuf> {
    if let Some(found) = crate::install::install(flag, None) {
        return Some(found.root);
    }
    map.ancestors().skip(1).find_map(|a| {
        [a.join("gamefiles_shard"), a.to_path_buf()]
            .into_iter()
            .find(|p| sf_install::is_install(p))
    })
}

/// The mods a run plays with (`docs/MODS.md` §3a): `mods.json` at the mount root — the install,
/// or the folder `OPENFORCE_MODS_ROOT` names. Resolved where a load begins; the set is the same
/// value for the database and for the mounts it makes.
fn mod_set(install: &Path) -> sf_mod::ModSet {
    sf_mod::ModSet::resolve(&sf_mod::mods_root(install))
}

/// Say the mod set once per process: the loader's notes, then the mods in load order. The plain
/// game prints nothing. The mod-set hash is deliberately **not** printed: it is computed on demand
/// (`ModSet::hash`), and hashing a package means reading its entries unless its index carries the
/// `stream` line — a start must not read a package's payload (lane modboot19). A save records it
/// and the options page shows it.
fn announce_mod_set(set: &sf_mod::ModSet) {
    static ANNOUNCED: std::sync::Once = std::sync::Once::new();
    ANNOUNCED.call_once(|| {
        for note in set.notes() {
            eprintln!("spellforce: mods: {note}");
        }
        for warning in set.sfsf_warnings() {
            eprintln!("spellforce: mods: warning: {warning}");
        }
        if !set.is_empty() {
            eprintln!("spellforce: mods: {} in load order", set.ids().join(", "));
        }
    });
}

/// The install's paks, mounted, then the mod set's trees on top (`docs/MODS.md` §4: the later
/// mount wins, so a mod's `script/`, `texture/` and `sound/` files shadow the base copies).
fn mount_paks_with(install: &Path, mods: Option<&sf_mod::ModSet>) -> R<sf_io::vfs::Vfs> {
    let mut vfs = sf_io::vfs::Vfs::new();
    // The base paks, or the packed install's `base.ofpak` (which serves the same names), then
    // the delivery's patches (`docs/spec/ASSETS-04-PACK.md`).
    let mounted = sf_assets::gamedata::mount_install_base(&mut vfs, install, "")
        .map_err(|e| err(ErrorKind::Io, format!("{}: {e}", install.display())))?;
    if mounted.paks == 0 && !mounted.packed {
        return Err(err(
            ErrorKind::Io,
            format!("{}: no pak/ folder and no base.ofpak", install.display()),
        ));
    }
    let owned;
    let set = match mods {
        Some(set) => set,
        None => {
            owned = mod_set(install);
            &owned
        }
    };
    for note in set.mount(&mut vfs) {
        eprintln!("spellforce: mods: {note}");
    }
    Ok(vfs)
}

/// The job table from the paks (`data/jobdata.des`).
pub(super) fn job_table(vfs: &sf_io::vfs::Vfs) -> R<JobTable> {
    let bytes = vfs.read_virtual("data/jobdata.des")?;
    let doc = sf_assets::DesDocument::parse(&bytes)?;
    JobTable::from_des(&doc).map_err(|e| err(ErrorKind::Parse, format!("JobData.des: {e}")))
}

/// The install's two data files as the join handshake spells them (NET-01-01): `GameData.cff` and
/// `jobdata.des`, each hashed whole out of the file the game itself loads. `GameData.cff` is the
/// install's loose `data/GameData.cff` (what the boot reads), else the mounted copy a packed
/// install serves; `jobdata.des` is the mount's (`data/jobdata.des`, loose or in the paks). A file
/// the install does not have hashes to 0, which the handshake refuses readably - the engine
/// asserts on a missing file instead (`CNetMain::ExeCrcCalc: File not found: %s`).
pub(crate) fn install_file_hashes(install: &std::path::Path) -> (u64, u64) {
    let mut gamedata = std::fs::read(install.join("data").join("GameData.cff"))
        .ok()
        .map(|bytes| sf_net::proto::file_hash(&bytes));
    let Ok(vfs) = mount_paks_with(install, None) else {
        return (gamedata.unwrap_or(0), 0);
    };
    if gamedata.is_none() {
        gamedata = vfs
            .read_virtual("data/gamedata.cff")
            .ok()
            .map(|bytes| sf_net::proto::file_hash(&bytes));
    }
    let jobdata = vfs
        .read_virtual("data/jobdata.des")
        .ok()
        .map(|bytes| sf_net::proto::file_hash(&bytes))
        .unwrap_or(0);
    (gamedata.unwrap_or(0), jobdata)
}

/// The tutorial hero of the paks (`figure_templates/ft_tutorial.des`, UI-01-41): the sheet, the
/// items it wears, the `[Ability<n>]` levels of its `[Character]` block and its `[Plans]` board.
/// The same shape reads every predefined template of `figure_template\predefined\` (the SotP
/// `pdc3_*` family and the free-game `pdc_*` family, PLAY-01-03/-09), so [`TemplateHero`] names
/// it where the file is not the prologue's.
#[derive(Clone, Debug)]
pub struct TutorialHero {
    /// The `[Character]` block: name, sex, head, level, the seven base attributes.
    pub choice: AvatarChoice,
    /// The `[Equipment]`/`[Spells]` blocks ([`StarterKit`]).
    pub kit: StarterKit,
    /// The ten ability slots `[school, spec, level]`: the school of each `[Ability<n>]` block at
    /// its `Level`, then each `DataN = spec, level` row as that specialisation's slot.
    pub abilities: Vec<[u8; 3]>,
    /// `[Plans] [Building]`/`[Unit]`: the prologue's plan board.
    pub plans: sf_game::rts::PlanKit,
    /// `[Character] Gold`, `Silver`, `Copper` as one copper total (100 copper to a silver, 100
    /// silver to a gold, GdsActions.lua's `TransferMoney`). The engine's character loader
    /// (`0x0059E820`) reads the three into the hero block's words `+0xA9`/`+0xA5`/`+0xA1`, so a
    /// template start carries its own purse (PLAY-01-23).
    pub wallet_copper: u32,
}

impl TutorialHero {
    /// Read `ft_tutorial.des`.
    pub fn from_des(doc: &sf_assets::DesDocument) -> Option<TutorialHero> {
        let choice = AvatarChoice::from_template(doc)?;
        let character = doc.root.child("Character");
        let mut abilities: Vec<[u8; 3]> = Vec::new();
        for block in character.into_iter().flat_map(|c| c.children()) {
            let Some(school) = block
                .name
                .strip_prefix("Ability")
                .and_then(|n| n.parse::<u8>().ok())
                .filter(|n| (1..=7).contains(n))
            else {
                continue;
            };
            let level = block
                .record("Level")
                .and_then(|r| r.as_u32())
                .and_then(|l| u8::try_from(l).ok())
                .unwrap_or(1)
                .max(1);
            abilities.push([school, 0, level]);
            for record in block.all_records() {
                let Some(list) = record.as_u32_list() else {
                    continue;
                };
                if let [spec, level] = list.as_slice() {
                    if let (Ok(spec), Ok(level)) = (u8::try_from(*spec), u8::try_from(*level)) {
                        if spec != 0 && spec != 0xFF {
                            abilities.push([school, spec, level.max(1)]);
                        }
                    }
                }
            }
        }
        abilities.truncate(10);
        abilities.resize(10, [0xFF; 3]);
        // The template's purse (`[Character] Gold/Silver/Copper`; 100 copper to a silver).
        let money = |key: &str| {
            character
                .and_then(|c| c.record(key))
                .and_then(|r| r.as_u32())
                .unwrap_or(0)
        };
        let wallet_copper = money("Copper")
            .saturating_add(money("Silver").saturating_mul(100))
            .saturating_add(money("Gold").saturating_mul(10_000));
        Some(TutorialHero {
            choice,
            kit: StarterKit::from_des(doc),
            abilities,
            plans: sf_game::rts::PlanKit::from_des(doc),
            wallet_copper,
        })
    }
}

/// The tutorial hero of the paks (`figure_templates/ft_tutorial.des`): the sheet and the kit.
pub(super) fn tutorial_hero(vfs: &sf_io::vfs::Vfs) -> Option<TutorialHero> {
    let bytes = [
        "figure_templates/ft_tutorial.des",
        "figure_template/ft_tutorial.des",
    ]
    .iter()
    .find_map(|path| vfs.read_virtual(path).ok())?;
    let doc = sf_assets::DesDocument::parse(&bytes).ok()?;
    TutorialHero::from_des(&doc)
}

/// A hero read from a `.des` template (`figure_template\`): the same shape as
/// [`TutorialHero`], named for the predefined families (`figure_template\predefined\`, the
/// SotP `pdc3_*` and the free-game `pdc_*`, PLAY-01-03/-09).
pub type TemplateHero = TutorialHero;

/// A predefined hero of `figure_template\predefined\` (PLAY-01-03's codes 2 and 8): the same
/// template shape the prologue's hero uses.
pub(super) fn predefined_template(vfs: &sf_io::vfs::Vfs, stem: &str) -> Option<TemplateHero> {
    let bytes = vfs
        .read_virtual(&format!("figure_template/predefined/{stem}.des"))
        .or_else(|_| vfs.read_virtual(&format!("figure_templates/predefined/{stem}.des")))
        .ok()?;
    let doc = sf_assets::DesDocument::parse(&bytes).ok()?;
    TutorialHero::from_des(&doc)
}

/// Every predefined hero the paks ship (`figure_template\predefined\*.des`), by lower-case
/// stem: the SotP `pdc3_01p`..`pdc3_10s` family (level 28, PLAY-01-09) and the free-game
/// `pdc_01`.. family (PLAY-01-03 code 8). A file that does not read is left out.
pub(super) fn predefined_templates(vfs: &sf_io::vfs::Vfs) -> BTreeMap<String, TemplateHero> {
    let mut out = BTreeMap::new();
    for key in vfs.keys() {
        let normalised = sf_io::vfs::normalise(key);
        let Some(rest) = normalised
            .strip_prefix("figure_template/predefined/")
            .or_else(|| normalised.strip_prefix("figure_templates/predefined/"))
        else {
            continue;
        };
        let Some(stem) = rest.strip_suffix(".des") else {
            continue;
        };
        if stem.is_empty() || out.contains_key(stem) {
            continue;
        }
        if let Some(hero) = predefined_template(vfs, stem) {
            out.insert(stem.to_string(), hero);
        }
    }
    out
}

/// The starter kits of the paks (`figure_template/starterkit/sk_<school><spec>.des`), by
/// `(school, specialisation)`. A kit that is missing or unreadable is left out.
pub(super) fn starter_kits(vfs: &sf_io::vfs::Vfs) -> BTreeMap<(u8, u8), StarterKit> {
    let mut kits = BTreeMap::new();
    for archetype in Archetype::ALL {
        for spec in 1..=archetype.specs() {
            let Ok(bytes) = vfs.read_virtual(&archetype.kit_path(spec)) else {
                continue;
            };
            if let Ok(doc) = sf_assets::DesDocument::parse(&bytes) {
                kits.insert((archetype.school(), spec), StarterKit::from_des(&doc));
            }
        }
    }
    kits
}

/// The campaign starter kit's plans (`figure_template\starterkit\<stem>.des`, read by the game
/// start 0x00599040 for a new campaign game; PLAY-01-07's kit table: `sk_all` for slot 0,
/// `sk_all_addoncampaign` for slot 1; RTS-01-17).
pub(super) fn campaign_plan_kit(
    vfs: &sf_io::vfs::Vfs,
    stem: &str,
) -> Option<sf_game::rts::PlanKit> {
    starter_kit_doc(vfs, stem)
        .map(|doc| sf_game::rts::PlanKit::from_des(&doc))
        .filter(|k| !k.is_empty())
}

/// The campaign starter kit's rune board (`[Creo] [Runeboard]` of
/// `figure_template\starterkit\<stem>.des`; HERO-01-02).
pub(super) fn campaign_rune_kit(
    vfs: &sf_io::vfs::Vfs,
    stem: &str,
) -> Vec<(sf_game::heroes::BoardSlot, u16)> {
    starter_kit_doc(vfs, stem)
        .map(|doc| StarterKit::from_des(&doc).runeboard)
        .unwrap_or_default()
}

/// A starter-kit document by stem. The engine asks for the singular
/// `figure_template\starterkit\` (PLAY-01-06's data trap: the per-school kits ship under the
/// plural spelling), so both are tried.
fn starter_kit_doc(vfs: &sf_io::vfs::Vfs, stem: &str) -> Option<sf_assets::DesDocument> {
    [
        format!("figure_template/starterkit/{stem}.des"),
        format!("figure_templates/starterkit/{stem}.des"),
    ]
    .iter()
    .find_map(|path| vfs.read_virtual(path).ok())
    .and_then(|bytes| sf_assets::DesDocument::parse(&bytes).ok())
}

/// The game data a world is built from: read once at boot, reused for every map.
#[derive(Clone, Debug)]
pub struct Catalogs {
    /// `data/GameData.cff`, when the install has it.
    /// Shared (perf3-r68): the hero preview's worker opens its art from it without a copy (a
    /// copy was 74 ms on the window thread).
    pub database: Option<std::sync::Arc<sf_data::Database>>,
    /// Footprints of objects and buildings.
    pub footprints: Option<FootprintCatalog>,
    /// The unit table figures are created from (shared with every world, for script spawns).
    pub units: Option<std::sync::Arc<sf_game::units::UnitCatalog>>,
    /// The loot tables (chunks 2003, 2024, 2040, 2065), handed to every world built.
    pub loot: Option<sf_game::LootCatalog>,
    /// The merchants, their rates and goods and the item rules (chunks 2041, 2042, 2047, 2017,
    /// 2072), handed to every world built (ITEM-01).
    pub trade: Option<std::sync::Arc<sf_game::TradeCatalog>>,
    /// The experience tables (chunks 2024, 2048), handed to every world built (FIG-STAT-T6).
    pub xp: Option<std::sync::Arc<sf_game::experience::XpCatalog>>,
    /// The spell data (chunks 2002, 2054, 2018, 2026), handed to every world built (SPELL-01).
    pub spells: Option<sf_game::spells::SpellCatalog>,
    /// The RTS tables (buildings, costs, army units; RTS-01).
    pub rts: Option<std::sync::Arc<sf_game::rts::RtsCatalog>>,
    /// The footprints again, shared with the worlds that place buildings.
    pub footprints_shared: Option<std::sync::Arc<FootprintCatalog>>,
    /// The job table from the paks' `JobData.des`.
    pub jobs: JobTable,
    /// The starter kits of the new-campaign avatar, by `(school, specialisation)`.
    pub kits: BTreeMap<(u8, u8), StarterKit>,
    /// The tutorial hero (`FT_Tutorial.des`, UI-01-41): its sheet, kit, abilities and plans.
    pub tutorial: Option<TutorialHero>,
    /// The plans a new campaign starts with (`SK_ALL.des`, RTS-01-17).
    pub plan_kit: Option<sf_game::rts::PlanKit>,
    /// The rune board a new campaign starts with (`SK_ALL.des`, HERO-01-02).
    pub rune_kit: Vec<(sf_game::heroes::BoardSlot, u16)>,
    /// The addon campaign's kit (`SK_all_addoncampaign.des`, PLAY-01-08): the six races'
    /// workers and plans a Breath of Winter start owns.
    pub plan_kit_addon: Option<sf_game::rts::PlanKit>,
    /// The addon campaign kit's rune board.
    pub rune_kit_addon: Vec<(sf_game::heroes::BoardSlot, u16)>,
    /// The predefined heroes of `figure_template\predefined\` (PLAY-01-03's codes 2 and 8):
    /// the SotP `pdc3_*` family (level 28) and the free-game `pdc_*` family, by lower-case
    /// stem. A file that is missing or unreadable is left out.
    pub predefined: BTreeMap<String, TemplateHero>,
    /// The rune and hero tables (chunks 2003, 2013, 2005, 2006, 2067; HERO-01).
    pub heroes: Option<std::sync::Arc<sf_game::heroes::HeroCatalog>>,
    /// The campaign's portal and platform tables (`GameData.cff` 2053/2052, CAMPAIGN-01-03).
    pub campaign: sf_game::CampaignTables,
    /// What was missing.
    pub notes: Vec<String>,
}

/// The starter kit a new avatar wears: the school kit's, with `extra`'s `[Equipment]` worn over it
/// (a slot `extra` names takes its item; every other slot keeps the school kit's). `[Spells]` and
/// the rune board are not merged here - the spell preset is a separate read (SAV-10).
pub(crate) fn merged_starter(
    school: &sf_game::avatar::StarterKit,
    extra: Option<&sf_game::avatar::StarterKit>,
) -> sf_game::avatar::StarterKit {
    let mut kit = school.clone();
    let Some(extra) = extra else {
        return kit;
    };
    for (slot, item) in &extra.equipment {
        kit.equipment.retain(|(s, _)| s != slot);
        kit.equipment.push((*slot, *item));
    }
    kit
}

impl Catalogs {
    /// Read the catalogues of an install (`None`: none are available and the notes say so).
    pub fn load(install: Option<&Path>) -> R<Catalogs> {
        let mut notes = Vec::new();
        // The mod set of this run (`docs/MODS.md` §3a): resolved once here, so the database the
        // simulation reads and the file trees its paks are read through are the same set.
        let mods = install.map(mod_set);
        if let Some(set) = &mods {
            announce_mod_set(set);
            // The enabled mods' and the session's converted textures, HD models and audio are
            // looked up before the curated folder's own (the one resolver, MOD-02-40).
            set.register_asset_layers();
        }
        let database = match install.map(|i| crate::install::data_dir(i).join("GameData.cff")) {
            Some(cff) if cff.is_file() => {
                let loaded = match &mods {
                    Some(set) => set.load_database(&cff),
                    None => sf_data::Database::load(&cff).map_err(|e| e.to_string()),
                };
                Some(loaded.map_err(|e| err(ErrorKind::Parse, format!("{}: {e}", cff.display())))?)
            }
            _ => {
                notes
                    .push("no GameData.cff: footprints are not placed and figures are bare".into());
                None
            }
        };
        let footprints = database.as_ref().map(FootprintCatalog::from_database);
        let units = database
            .as_ref()
            .map(|db| std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(db)));
        let loot = database.as_ref().map(sf_game::LootCatalog::from_database);
        let trade = database
            .as_ref()
            .map(|db| std::sync::Arc::new(sf_game::TradeCatalog::from_database(db)));
        let xp = database
            .as_ref()
            .map(|db| std::sync::Arc::new(sf_game::experience::XpCatalog::from_database(db)));
        let spells = database
            .as_ref()
            .map(sf_game::spells::SpellCatalog::from_database);
        let rts = database
            .as_ref()
            .map(|db| std::sync::Arc::new(sf_game::rts::RtsCatalog::from_database(db)));
        let heroes = database
            .as_ref()
            .map(|db| std::sync::Arc::new(sf_game::heroes::HeroCatalog::from_database(db)));
        let campaign = database
            .as_ref()
            .map(sf_game::CampaignTables::from_database)
            .unwrap_or_default();
        let footprints_shared = footprints.clone().map(std::sync::Arc::new);
        let paks = install
            .map(|i| mount_paks_with(i, mods.as_ref()))
            .transpose();
        let jobs = match paks.as_ref().map(|p| p.as_ref().map(job_table)) {
            Ok(Some(Ok(jobs))) => jobs,
            other => {
                let why = match other {
                    Ok(Some(Err(e))) => e.to_string(),
                    Err(e) => e.to_string(),
                    _ => "no install".to_string(),
                };
                notes.push(format!("no job table ({why}): every job takes 0 ms"));
                JobTable::from_millis(&[])
            }
        };
        let kits = match &paks {
            Ok(Some(vfs)) => starter_kits(vfs),
            _ => BTreeMap::new(),
        };
        let tutorial = match &paks {
            Ok(Some(vfs)) => tutorial_hero(vfs),
            _ => None,
        };
        let plan_kit = match &paks {
            Ok(Some(vfs)) => campaign_plan_kit(vfs, "sk_all"),
            _ => None,
        };
        let rune_kit = match &paks {
            Ok(Some(vfs)) => campaign_rune_kit(vfs, "sk_all"),
            _ => Vec::new(),
        };
        let (plan_kit_addon, rune_kit_addon) = match &paks {
            Ok(Some(vfs)) => (
                campaign_plan_kit(vfs, "sk_all_addoncampaign"),
                campaign_rune_kit(vfs, "sk_all_addoncampaign"),
            ),
            _ => (None, Vec::new()),
        };
        let predefined = match &paks {
            Ok(Some(vfs)) => predefined_templates(vfs),
            _ => BTreeMap::new(),
        };
        Ok(Catalogs {
            plan_kit,
            rune_kit,
            plan_kit_addon,
            rune_kit_addon,
            predefined,
            heroes,
            campaign,
            database: database.map(std::sync::Arc::new),
            footprints,
            units,
            loot,
            trade,
            xp,
            spells,
            rts,
            footprints_shared,
            jobs,
            kits,
            tutorial,
            notes,
        })
    }

    /// Give a world the rules its monsters fight by: the races and the faction matrix of the
    /// battle check and the sight pass (FIG-JOB-T3, -T5). Without GameData the world has no
    /// battle AI (monsters stand still), which is said in the notes.
    pub fn arm_world(&self, world: &mut World) {
        // Figures the scripts spawn are built from the unit table (FIG-STAT-T2, SCRIPT-01-T4).
        if world.units.is_none() {
            world.units = self.units.clone();
        }
        if world.xp.catalog.is_none() {
            world.xp.catalog = self.xp.clone();
        }
        // The merchants hold the tables' goods unless a loaded save set theirs (ITEM-01-4).
        if world.trade.catalog.is_none() {
            if let Some(trade) = &self.trade {
                world.trade.install(trade.clone());
            }
        }
        if world.heroes.catalog.is_none() {
            world.heroes.catalog = self.heroes.clone();
        }
        // A save of an older OpenForce holds three worker runes under each other's page
        // (SAVE-01-80): each goes to its own race's place.
        if let Some(catalog) = world.heroes.catalog.clone() {
            for board in world.heroes.boards.values_mut() {
                board.settle_workers(&catalog);
            }
        }
        if world.battle.is_none() {
            if let Some(db) = &self.database {
                world.set_battle_rules(sf_game::BattleRules::from_database(db));
                world.enable_creature_ai();
            }
        }
        // The spells of the install (without GameData the world knows Pain alone).
        if let Some(spells) = &self.spells {
            if world.handlers.spells.len() < spells.len() {
                world.handlers.spells = spells.clone();
            }
        }
    }

    /// The spells of the hero's spell bar (SPELL-01-03): the memorised spells of the starter kit
    /// of the hero's school and specialisation (its ability slots `[school, spec, level]`), or of
    /// the tutorial template (a new game's; a save has its own memory, `teach_hero`).
    pub fn hero_spells(&self, abilities: &[[u8; 3]], tutorial: bool) -> Vec<u16> {
        let Some(spells) = &self.spells else {
            return vec![sf_game::spells::SpellRow::pain().id];
        };
        if tutorial {
            if let Some(hero) = &self.tutorial {
                let bar = hero.kit.bar_spells(spells);
                if !bar.is_empty() {
                    return bar;
                }
            }
        }
        let kit = abilities
            .iter()
            .find(|[school, spec, _]| *school != 0xFF && *spec != 0 && *spec != 0xFF)
            .and_then(|[school, spec, _]| self.kits.get(&(*school, *spec)));
        kit.map(|k| k.bar_spells(spells)).unwrap_or_default()
    }

    /// Give `hero` its spell book and spell bar (SPELL-01-25). A world that holds a spell memory
    /// (a loaded save, DB chunk 0x07DB) keeps it; a new game starts from the kit: its scrolls go
    /// into the book (installed), its memorised spells into the memory. `template` is the shipped
    /// `.des` character the start loaded (`figure_template\predefined\...`, the SotP `PDC3_...`):
    /// the engine's "Presetting Inventory" step (`0x0058FC90` -> the preset reader `0x0059F930`)
    /// reads that file's `[Spells] [Spellbook]`/`[Memorized] [Hero0]`, so a predefined hero's own
    /// spell book wins over the school's kit (which carries the created hero's starting spells).
    pub fn teach_hero(
        &self,
        world: &mut World,
        hero: u16,
        abilities: &[[u8; 3]],
        tutorial: bool,
        template: Option<&sf_game::StarterKit>,
    ) {
        use sf_game::spellmemory::MEMORY_SLOTS;
        // The hero's own player (a multiplayer game teaches every human's, MP-01-20b; the
        // single game's hero is owner 1's).
        let owner = world
            .figure(hero)
            .map_or(sf_game::avatar::HERO_OWNER, |f| f.owner);
        if world.has_spell_memory(owner, 0) {
            world.sync_spell_bar(owner, 0, hero);
            return;
        }
        let tutorial_kit = self
            .tutorial
            .as_ref()
            .map(|hero| &hero.kit)
            .filter(|k| tutorial && !k.memorized.is_empty());
        let kit = tutorial_kit.or(template).or_else(|| {
            abilities
                .iter()
                .find(|[school, spec, _]| *school != 0xFF && *spec != 0 && *spec != 0xFF)
                .and_then(|[school, spec, _]| self.kits.get(&(*school, *spec)))
        });
        let Some(kit) = kit.filter(|_| self.spells.is_some()) else {
            // Without the install's spells the world knows Pain alone.
            world.set_spellbook(hero, self.hero_spells(abilities, tutorial));
            return;
        };
        let none = sf_game::items::ItemCatalog::default();
        let rules = self.units.as_ref().map_or(&none, |u| u.item_rules());
        let mut memory = [0u16; MEMORY_SLOTS];
        for scroll in &kit.spellbook {
            world.give_spell_item(owner, *scroll, rules);
        }
        for (cell, item) in memory.iter_mut().zip(&kit.memorized) {
            // A memorised spell is known too.
            world.give_spell_item(owner, *item, rules);
            *cell = *item;
        }
        world.set_spell_memory(owner, 0, Some(hero), memory);
    }

    /// Put the spells `spells` (ids, bar order) into the hero's memory as their installed spell
    /// items (`set hero_spells` of the scenarios); a spell without an installed item keeps its
    /// place on the bar without one.
    pub fn memorise_spell_ids(&self, world: &mut World, hero: u16, spells: &[u16]) {
        use sf_game::spellmemory::MEMORY_SLOTS;
        let owner = sf_game::avatar::HERO_OWNER;
        let Some(catalog) = self.spells.as_ref() else {
            world.set_spellbook(hero, spells.to_vec());
            return;
        };
        let none = sf_game::items::ItemCatalog::default();
        let rules = self.units.as_ref().map_or(&none, |u| u.item_rules());
        let item_of = |spell: u16| {
            catalog
                .item_spells()
                .filter(|(_, s)| *s == spell)
                .map(|(i, _)| i)
                .find(|i| {
                    world
                        .loot
                        .catalog
                        .as_ref()
                        .and_then(|c| c.item(*i))
                        .is_some_and(|info| info.kind == 5)
                })
        };
        let mut memory = [0u16; MEMORY_SLOTS];
        let items: Vec<Option<u16>> = spells.iter().map(|s| item_of(*s)).collect();
        for (cell, item) in memory.iter_mut().zip(&items) {
            if let Some(item) = item {
                *cell = *item;
            }
        }
        for item in items.iter().flatten() {
            world.give_spell_item(owner, *item, rules);
        }
        world.set_spell_memory(owner, 0, Some(hero), memory);
        if items.iter().any(Option::is_none) {
            world.set_spellbook(hero, spells.to_vec());
        }
    }

    /// The tutorial hero at `at` (UI-01-41): the template's sheet, worn items and head. `None`
    /// without the unit tables or the template.
    pub fn tutorial_avatar(&self, at: Cell) -> Option<(Figure, AvatarChoice)> {
        let units = self.units.as_ref()?;
        let hero = self.tutorial.as_ref()?;
        let mut figure = units.build_avatar(&hero.choice, &hero.kit, at);
        figure.cell = at;
        figure.destination = at;
        Some((figure, hero.choice.clone()))
    }

    /// The avatar of a new campaign for `choice` at `at` (FIG-STAT-T3). `None` without the unit
    /// tables.
    pub fn new_avatar(&self, choice: &AvatarChoice, at: Cell) -> Option<Figure> {
        self.new_avatar_with(choice, None, at)
    }

    /// [`Catalogs::new_avatar`] with a campaign's own starter kit (`extra`, MOD-02-24/SAV-10): the
    /// school kit the creation screen chose gives the base, and the campaign kit's `[Equipment]`
    /// slots are worn after it, so a slot the campaign kit names takes the campaign's item and the
    /// rest keep the school kit's. The engine reads the campaign kit through the same preset
    /// reader after the school one (`startGame_helper` `0x0018FC90` -> `0x0059F930`); whether that
    /// reader clears the avatar's arrays before it fills them is not read, so this keeps the school
    /// kit's slots the campaign kit leaves empty (recorded in `docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md`).
    pub fn new_avatar_with(
        &self,
        choice: &AvatarChoice,
        extra: Option<&sf_game::avatar::StarterKit>,
        at: Cell,
    ) -> Option<Figure> {
        let units = self.units.as_ref()?;
        let school = self
            .kits
            .get(&(choice.archetype.school(), choice.spec))
            .cloned()
            .unwrap_or_default();
        let kit = merged_starter(&school, extra);
        let mut figure = units.build_avatar(choice, &kit, at);
        figure.cell = at;
        figure.destination = at;
        // The engine's creation values for what the world does not model otherwise (FIG-STAT-T5):
        // the avatar's clan (28, its player's), the "no action" job records and the scale. A
        // loaded avatar is built through `figrecord`'s defaults; without them here a new game's
        // avatar and a loaded one differed in the world hash (SAVE-01-T18).
        sf_gamesave::figrecord::EngineDefaults::from_database(self.database.as_deref())
            .apply_modelled(&mut figure, true);
        Some(figure)
    }

    /// The hero a predefined template describes, at `at`, under `name` (the creation screen's):
    /// the template's sheet, level and worn items (PLAY-01-09: the level-28 SotP family; the
    /// free-game `pdc_*` family). `None` without the unit tables.
    pub fn template_avatar(&self, hero: &TemplateHero, name: &str, at: Cell) -> Option<Figure> {
        let units = self.units.as_ref()?;
        let mut choice = hero.choice.clone();
        let name = name.trim();
        if !name.is_empty() {
            choice.name = name.to_string();
        }
        let mut figure = units.build_avatar(&choice, &hero.kit, at);
        figure.cell = at;
        figure.destination = at;
        // The engine's creation values, as for a created avatar (SAVE-01-T18).
        sf_gamesave::figrecord::EngineDefaults::from_database(self.database.as_deref())
            .apply_modelled(&mut figure, true);
        Some(figure)
    }
}

/// Build the world from a map: footprints and the job table when the install is known, and the
/// map's unit placements as figures.
pub fn load_world(map: &Path, install: Option<&Path>) -> R<LoadedWorld> {
    let catalogs = Catalogs::load(install)?;
    build_world(map, &catalogs)
}

/// Build the world of `map` from already-loaded catalogues.
pub fn build_world(map: &Path, catalogs: &Catalogs) -> R<LoadedWorld> {
    build_world_with(map, catalogs, &[])
}

/// [`build_world`] for a free game whose seats chose their races (FACTION-02-4): `seat_kinds[i]`
/// is the monument kind seat `i` of the map's start list plays from (`None` keeps the map's).
/// The seats' monuments are re-kinded in the document before anything is built from it, and
/// the world keeps the re-kinds (`rts.rekinds`) for every later copy of the map.
pub fn build_world_with(
    map: &Path,
    catalogs: &Catalogs,
    seat_kinds: &[Option<u16>],
) -> R<LoadedWorld> {
    let mut doc = sf_map::MapDocument::load(map)?;
    let rekinds = if seat_kinds.iter().any(Option::is_some) {
        use sf_game::rts::substitute;
        let r = substitute::rekind_seats(
            &substitute::map_monuments(&doc),
            &substitute::map_seats(&doc),
            seat_kinds,
        );
        substitute::apply(&mut doc, &r);
        r
    } else {
        Vec::new()
    };
    let notes = catalogs.notes.clone();
    let grid = MapGrid::from_map_with(&doc, catalogs.footprints.as_ref())
        .map_err(|e| err(ErrorKind::Parse, format!("{}: {e}", map.display())))?;
    let size = grid.size();
    let mut world = World::new(grid, catalogs.jobs.clone());
    // The map's platform (CAMPAIGN-01-03) and its portal objects (CAMPAIGN-01-01).
    world.platform = catalogs
        .campaign
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.default_arrival = catalogs.campaign.default_arrival(world.platform);
    world.place_campaign_objects(&doc);
    // The map's weather roulette (chunk `0x2C`, RENDER-03-19): the scheduler consumes its roll
    // byte against these weights.
    world.set_weather_roulette(
        doc.views
            .byte_list
            .as_ref()
            .map(|b| b.values.clone())
            .unwrap_or_default(),
    );
    // The campaign starts the player's bind points at the map's first bindstone object
    // (`AppMenu::StartGame` 0x00599040 reads the chunk-0x1E records of object 0x301 and takes the
    // first one, CAMPAIGN-01-B3). That cell is also the map's start for a death with no bind point
    // on the map yet (CAMPAIGN-01-16).
    if world.platform != 0 {
        if let Some(cell) = sf_game::campaign_bind_point(&doc) {
            world.map_start = Some(cell);
            world.add_bind_point(sf_game::BindPoint::at(world.platform, cell));
        }
    }
    world.loot.catalog = catalogs.loot.clone();
    catalogs.arm_world(&mut world);
    // The footprint tables the object change's grid re-stamp reads (CAMPAIGN-MAPS §6.2).
    world.footprints = catalogs.footprints_shared.clone();
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        catalogs.rts.clone(),
        catalogs.footprints_shared.clone(),
    );
    for r in &rekinds {
        eprintln!(
            "spellforce: note: the monument at ({}, {}) plays as {:#x} (was {:#x}, FACTION-02-4)",
            r.x, r.y, r.to, r.from
        );
    }
    world.rts.rekinds = rekinds;
    for note in &world.rts.map_notes {
        eprintln!("spellforce: note: {note}");
    }
    let mut placed = 0usize;
    if let Some(units) = &catalogs.units {
        placed = world.populate_from_map(&doc, units).len();
    } else {
        for p in &doc.views.objects {
            if p.is_loader_skipped() || p.w0 >= size || p.w1 >= size {
                continue;
            }
            if world
                .spawn_figure(p.unit_id(), Cell::new(p.w0, p.w1), 0)
                .is_some()
            {
                placed += 1;
            }
        }
    }
    // Every figure the map places knows its unit's spells (chunk 2026, the engine's spell book
    // built at figure creation): without this a hero or a caster that came with the map had an
    // empty book, so a selected hero showed no spells (r63, the owner's regression). A book a
    // save or a summon already set is kept - this fills the missing ones only.
    world.learn_unit_spells();
    // The chests hold their contents from the moment the map is built (LOOT-01-9).
    let chests: Vec<(u16, u16)> = crate::looting::chests_in(&doc, world.loot.catalog.as_ref())
        .iter()
        .map(|c| (c.handle, c.object))
        .collect();
    world.loot.roll_chests(&chests, world.rules.max_drop_items);
    let avatar = catalogs.new_avatar(&AvatarChoice::default(), Cell::new(0, 0));
    let start_point = world.campaign_start_place(&doc);
    Ok(LoadedWorld {
        world,
        notes,
        placed,
        avatar,
        start_point,
        avatar_spells: catalogs.hero_spells(&AvatarChoice::default().ability_slots(), false),
    })
}

/// The install's art and the map document the tile-texture list is read from, when available.
pub fn open_art(map: &Path, install: Option<&Path>) -> (Option<Art>, Option<sf_map::MapDocument>) {
    let Some(install) = install else {
        return (None, None);
    };
    (
        art_at(install, &sf_mod::mods_root(install)),
        sf_map::MapDocument::load(map).ok(),
    )
}

/// The art over the install's paks with the mod set at `mount_root` mounted on top, and over the
/// database that set produces: the renderer reads the same files and the same data the simulation
/// does (`docs/MODS.md` §3a). A mod's `script/sql_item.lua`, `script/sql_head.lua`,
/// `object/object_effect_*.lua` and `texture/` files therefore shadow the base copies (the later
/// mount wins, §4) instead of the game drawing the install's figure library.
fn art_at(install: &Path, mount_root: &Path) -> Option<Art> {
    let cff = crate::install::data_dir(install).join("GameData.cff");
    let set = sf_mod::ModSet::resolve(mount_root);
    let art = set
        .load_database(&cff)
        .and_then(|db| art_with_set(install, &set, &db).map_err(|e| e.to_string()));
    art.map_err(|e| eprintln!("spellforce: note: art unavailable: {e}"))
        .ok()
}

/// The art the creation screen's hero preview draws with: the install's paks with this run's mod
/// set mounted on top, read through the database that same set produced (the caller already holds
/// it). The preview therefore shows the figures a mod redefines, not the install's own.
pub(crate) fn art_with_mods(
    install: &Path,
    mount_root: &Path,
    database: &sf_data::Database,
) -> R<Art> {
    art_with_set(install, &sf_mod::ModSet::resolve(mount_root), database)
}

/// The install's paks alone, without the mod set's trees: for a caller that mounts the mods itself
/// (`shell::ui_art`, whose read order puts a mod before the install's loose folder).
pub(crate) fn mount_base_paks(install: &Path) -> R<sf_io::vfs::Vfs> {
    mount_paks_with(install, Some(&sf_mod::ModSet::default()))
}

/// The paks with `set`'s trees mounted after them, read as `database` describes.
fn art_with_set(install: &Path, set: &sf_mod::ModSet, database: &sf_data::Database) -> R<Art> {
    let vfs = mount_paks_with(install, Some(set))?;
    // The mods' own files win over the curated conversion of the base game (MOD-02-56).
    Art::from_vfs(vfs, database).map(|art| art.with_mods_root(Some(sf_mod::mods_root(install))))
}

/// [`open_art`] over a database that is already loaded.
pub fn open_art_with(
    map: &Path,
    install: &Path,
    database: &sf_data::Database,
) -> (Option<Art>, Option<sf_map::MapDocument>) {
    // The paks with the mod set's trees mounted after them, the way the database this art is
    // given was folded (`docs/MODS.md` §3a).
    let art = art_with_set(
        install,
        &sf_mod::ModSet::resolve(&sf_mod::mods_root(install)),
        database,
    )
    .map_err(|e| eprintln!("spellforce: note: art unavailable: {e}"))
    .ok();
    // A streaming load (PERF-01-RAM, `OPENFORCE_STREAM_TEXTURES`): the scene build answers each
    // texture with its file's shape only, and the window reads and uploads it at the scene
    // change, one file at a time. The map's texture bytes are never all in RAM.
    if let Some(art) = art.as_ref() {
        // On unless `=0` (the A/B). The window path draws the same scene as the non-streaming
        // load (round 46, streamwin-r46: the shell forwards `texture_art`, the first renderer
        // uploads, `extend` keeps the texture index, the busts read real files, the files'
        // verdicts come from the decoded copy; scenarios lead_portrait and streamwin_r46).
        if std::env::var("OPENFORCE_STREAM_TEXTURES").map_or(true, |v| v != "0") {
            art.set_streaming(true);
        }
    }
    (art, sf_map::MapDocument::load(map).ok())
}

/// The passable cell nearest the map centre (ring search), or the centre when none is found.
pub fn central_passable_cell(world: &World) -> Cell {
    let size = i32::from(world.grid.size());
    let mid = size / 2;
    for ring in 0..size {
        for dy in -ring..=ring {
            for dx in -ring..=ring {
                if dx.abs().max(dy.abs()) != ring {
                    continue;
                }
                let (Ok(x), Ok(y)) = (u16::try_from(mid + dx), u16::try_from(mid + dy)) else {
                    continue;
                };
                let cell = Cell::new(x, y);
                if i32::from(x) < size && i32::from(y) < size && world.grid.passable(cell) {
                    return cell;
                }
            }
        }
    }
    Cell::new(mid.max(0) as u16, mid.max(0) as u16)
}

/// The figure the player controls: `forced`, else the first live figure of owner 1 with unit id 0,
/// else `avatar` placed at `at` (default: the passable cell nearest the map centre). The avatar
/// is built from the creation choices ([`Catalogs::new_avatar`], FIG-STAT-T3); without the unit
/// tables (`None`) the figure is bare and its stats read 0.
pub fn choose_hero(
    world: &mut World,
    forced: Option<u16>,
    at: Option<Cell>,
    avatar: Option<Figure>,
) -> R<u16> {
    if let Some(index) = forced {
        return match world.figure(index) {
            Some(f) if !f.is_free() => Ok(index),
            _ => Err(err(
                ErrorKind::Schema,
                format!("--figure {index} is not a live figure"),
            )),
        };
    }
    if at.is_none() {
        // The avatar is the figure of creation task 10 (a rune hero or a worker is unit-less too).
        let existing = world.avatar();
        if let Some(index) = existing {
            return Ok(index);
        }
    }
    // The materialise placement (CAMPAIGN-01-10): a start cell that blocks itself — the
    // tutorial's first start point is its bindstone's anchor — puts the avatar on the nearest
    // free standing cell instead, or the avatar could never walk (its cell is in no sector).
    let wanted = at.unwrap_or_else(|| central_passable_cell(world));
    let cell = world.free_standing_near(wanted, 0, 8).unwrap_or(wanted);
    let full = || {
        err(
            ErrorKind::Limit,
            "the figure table is full; no room for the hero",
        )
    };
    let Some(mut figure) = avatar else {
        return world.spawn_figure(0, cell, HERO_OWNER).ok_or_else(full);
    };
    figure.cell = cell;
    figure.destination = cell;
    let index = world.free_slot().ok_or_else(full)?;
    world.insert(index, figure);
    // The avatar comes in idle like every new figure, so it fights back on its own.
    world.start_idle(index);
    Ok(index)
}

/// The opening hero and its spell bar: [`choose_hero`], then the spells the creation gave the
/// avatar (SPELL-01-03). Session setup, not a player's click - the map starts with this bar, and
/// no world exists to command before the window opens (MP-01-17).
pub fn choose_hero_with_book(
    world: &mut World,
    forced: Option<u16>,
    at: Option<Cell>,
    avatar: Option<Figure>,
    spells: &[u16],
) -> R<u16> {
    let hero = choose_hero(world, forced, at, avatar)?;
    world.set_spellbook(hero, spells.to_vec());
    Ok(hero)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod mod_tests {
    use super::*;
    use sf_data::Database;

    /// A scratch tree for the test's own mod (no installation is written).
    fn scratch(name: &str) -> PathBuf {
        let root =
            std::env::temp_dir().join(format!("openforce-modrun-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    /// A scratch mount root whose one mod replaces `script/sql_item.lua` with the smallest figure
    /// library a mod can ship: item 60 dressed in `figure_mod_probe`.
    fn dressed_mod_root(name: &str) -> PathBuf {
        let root = scratch(name);
        std::fs::create_dir_all(root.join("dressed/script")).unwrap();
        std::fs::write(
            root.join("mods.json"),
            br#"{ "mods": [ { "id": "dressed", "path": "dressed" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("dressed/sfmod.json"),
            br#"{ "id": "dressed", "version": "1.0", "name": "Dressed" }"#,
        )
        .unwrap();
        // The mod's own whole item library: the mount shadows the install's file by name.
        std::fs::write(
            root.join("dressed/script/sql_item.lua"),
            br#"return { [60] = { meshmalecold = "figure_mod_probe", meshfemalecold = "<undefined>", animset = "figure_mod_probe", race = 0, cat = 1, subcat = 11 } }
"#,
        )
        .unwrap();
        root
    }

    /// A mod's text overlay reaches the database the simulation reads: one creature row's
    /// `Stamina` is raised, and the unit built from that row has more life. Corpus-skipped (it
    /// needs a real `GameData.cff`); `docs/MODS.md` §7 names this as proven.
    #[test]
    fn a_mod_overlay_changes_a_units_life() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let cff = install.join("data").join("GameData.cff");
        let Ok(base) = Database::load(&cff) else {
            eprintln!("skipped: no GameData.cff");
            return;
        };
        let plain = sf_game::units::UnitCatalog::from_database(&base);
        let Some(unit_id) = plain.unit_ids().find(|id| plain.is_spawnable(*id)) else {
            eprintln!("skipped: no spawnable unit");
            return;
        };
        let Some(creo) = plain.unit(unit_id).map(|d| d.creo_id) else {
            eprintln!("skipped: no creature row");
            return;
        };
        let stamina = base
            .table(2005)
            .and_then(|t| t.iter().find(|r| r.u16("CreoID") == Some(creo)))
            .and_then(|r| r.i16("Stamina"))
            .unwrap_or(0);
        let before = plain
            .build_figure(unit_id, sf_game::Cell::new(0, 0), 0, 0)
            .map(|f| f.stats.life.max());
        let raised = stamina.saturating_add(100);

        let root = scratch("life");
        std::fs::create_dir_all(root.join("more_life/data")).unwrap();
        std::fs::write(
            root.join("mods.json"),
            br#"{ "mods": [ { "id": "more_life", "path": "more_life" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("more_life/sfmod.json"),
            br#"{ "id": "more_life", "version": "1.0", "name": "More life" }"#,
        )
        .unwrap();
        std::fs::write(
            root.join("more_life/data/2005.json"),
            format!(
                r#"{{ "rows": [ {{ "key": {creo}, "fields": {{ "Stamina": {raised} }} }} ] }}"#
            ),
        )
        .unwrap();

        let set = sf_mod::ModSet::resolve(&root);
        assert_eq!(set.ids(), vec!["more_life".to_string()]);
        assert_eq!(set.hash().len(), 16, "a stable mod-set hash");
        let merged = set.load_database(&cff).unwrap();
        let after_row = merged
            .table(2005)
            .and_then(|t| t.iter().find(|r| r.u16("CreoID") == Some(creo)))
            .and_then(|r| r.i16("Stamina"));
        assert_eq!(
            after_row,
            Some(raised),
            "the overlay's row is in the database"
        );

        let modded = sf_game::units::UnitCatalog::from_database(&merged);
        let after = modded
            .build_figure(unit_id, sf_game::Cell::new(0, 0), 0, 0)
            .map(|f| f.stats.life.max());
        if let (Some(before), Some(after)) = (before, after) {
            assert!(
                after > before,
                "life of unit {unit_id} (creature {creo}): {before} -> {after}"
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A mod's `script/sql_item.lua` reaches the renderer's own art: the figure library the game
    /// draws figures from is the mod's, not the install's (`docs/MODS.md` §3a, the later mount
    /// wins §4). Corpus-skipped (it needs the install's paks, which hold the base file).
    #[test]
    fn a_mods_sql_item_reaches_the_renderer() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        // No mods: the install's own figure library.
        let plain_root = scratch("art-plain");
        let Some(base) = art_at(&install, &plain_root) else {
            eprintln!("skipped: the install's art does not open");
            let _ = std::fs::remove_dir_all(&plain_root);
            return;
        };
        let Some(before) = base.item_mesh(60, false).map(str::to_string) else {
            eprintln!("skipped: the install's sql_item has no item 60");
            let _ = std::fs::remove_dir_all(&plain_root);
            return;
        };
        drop(base);

        let root = dressed_mod_root("art");

        let Some(art) = art_at(&install, &root) else {
            panic!("the modded art opens");
        };
        assert_eq!(
            art.item_mesh(60, false),
            Some("figure_mod_probe"),
            "the game's art reads the mod's sql_item.lua"
        );
        assert_ne!(art.item_mesh(60, false), Some(before.as_str()));

        let _ = std::fs::remove_dir_all(&root);
        let _ = std::fs::remove_dir_all(&plain_root);
    }

    /// The creation screen's hero preview opens [`art_with_mods`] over the database it already
    /// holds, so the preview draws the figures a mod redefines. Corpus-skipped.
    #[test]
    fn the_creation_screens_art_reads_the_mods() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            eprintln!("skipped: no install");
            return;
        };
        let root = dressed_mod_root("art-create");
        let cff = install.join("data").join("GameData.cff");
        let db = match sf_mod::ModSet::resolve(&root).load_database(&cff) {
            Ok(db) => db,
            Err(why) => {
                eprintln!("skipped: no GameData.cff ({why})");
                let _ = std::fs::remove_dir_all(&root);
                return;
            }
        };
        let art = art_with_mods(&install, &root, &db).expect("the modded art opens");
        assert_eq!(
            art.item_mesh(60, false),
            Some("figure_mod_probe"),
            "the creation screen's art reads the mod's sql_item.lua"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod placement_tests {
    use sf_game::rts::construction::{building_flags, BuildingRecord};
    use sf_game::{Cell, World};

    /// A loaded save's buildings are drawn by their construction, finished or not; the scene
    /// itself holds only the map's own buildings (RTS-01-22).
    #[test]
    fn a_players_building_is_no_part_of_the_loaded_scene() {
        let mut world = World::new(sf_game::MapGrid::flat(64), sf_game::JobTable::default());
        for (index, owner, flags) in [(1, 1, building_flags::COMPLETE), (2, 1, 0), (3, 0, 0)] {
            let cell = Cell::new(10 * index, 10);
            world.buildings.insert(
                index,
                sf_game::buildings::Building {
                    cell,
                    owner,
                    kind: 4,
                },
            );
            world.rts.records.insert(
                index,
                BuildingRecord {
                    cell,
                    owner,
                    kind: 4,
                    flags,
                    ..BuildingRecord::default()
                },
            );
        }
        let cells: Vec<u16> = super::render_placements(&world)
            .iter()
            .map(|p| p.cell.x)
            .collect();
        assert_eq!(cells, [30]);
    }
}
