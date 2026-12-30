// SPDX-License-Identifier: GPL-3.0-or-later
//! The free-game setup screen's shell glue (`UI-01-66`): the map list from the install, the
//! screen's input and image, Start (the chosen map, the hero template, the computer players)
//! and the end of the game.

use super::*;
use crate::play::TemplateHero;
use sf_ui::{FreeGameEvent, FreeGamePanel, FreeGameSetup, MapEntry, SeatInfo, SlotKind};

/// The free-game screen; its widget tree keeps the drawn picture (UI-TREE-15).
pub(super) struct FreeGameUi {
    pub(super) panel: FreeGamePanel,
    /// The 3-D hero of the hero step, shown on the stage (UI-01-66).
    pub(super) preview: Option<CreatorPreview>,
    /// The versus maps of `map\lan` a lobby adds to the list (MP-01-19), read once when a
    /// network mode is first chosen.
    pub(super) lan_maps: Option<Vec<MapEntry>>,
}

/// What the screen's Start handed over, until the game is built.
#[derive(Clone, Debug)]
pub(super) struct FreeStart {
    pub(super) setup: FreeGameSetup,
    /// The seats of the chosen map (the marker group of its `0x35` chunk).
    pub(super) seats: Vec<SeatInfo>,
    /// A multiplayer start's lobby data (MP-01-20b); `None` for the single game.
    pub(super) mp: Option<MpStart>,
    /// A versus map of `map\lan` started alone (the `versus-solo` option): a free game whatever
    /// the map's platform, as a lobby's start of it is.
    pub(super) versus: bool,
    /// Per seat, the race chosen in place of the seat's own (FACTION-02-4); `None` where the
    /// seat keeps its own. Only these re-kind a monument at load.
    pub(super) chosen: Vec<Option<u8>>,
}

/// One seat of a map as the map list builds it (MAP-01-15): its label and race from the marker,
/// and its team in a versus section (0 for a free game list).
fn seat_info(db: Option<&sf_data::Database>, k: &sf_map::Marker, team: u8) -> SeatInfo {
    SeatInfo {
        label: db
            .and_then(|db| db.text(k.label_id, sf_data::language::text_language()))
            .unwrap_or_default(),
        race: seat_race(db, k.label_id),
        one_race: named_race(db, k.label_id).is_some(),
        cell: (k.x, k.y),
        team,
    }
}

/// What a multiplayer free game builds its world from, the same on every peer (MP-01-20b): the
/// lobby's owner and team per seat and every human's hero card. The window's own owner only
/// picks which avatar it controls.
#[derive(Clone, Debug)]
pub(super) struct MpStart {
    /// This window's owner.
    pub(super) me: u16,
    /// The lobby's owner per seat, seat order (0: a closed seat).
    pub(super) owners: Vec<u16>,
    /// The players' team bytes from the lobby's teams (`sf_net::lobby::team_bytes`, MP-02-01).
    pub(super) clans: Vec<(u16, u8)>,
    /// Every human player's hero card, by owner (this window's own included).
    pub(super) heroes: std::collections::BTreeMap<u16, sf_net::hero::HeroCard>,
    /// Whether the host spreads a group order's plans over ticks (`Game.OrderStagger`, ours,
    /// PERF-01-STAGGER-18): every peer builds its world with the host's value, so lockstep stays
    /// in sync whichever way the joiners set their own row.
    pub(super) order_stagger: bool,
    /// The host's "Formations fight on the way" (`Game.FormationFight`, ours, FORMATION-01-11).
    pub(super) formation_fight: bool,
    /// The host's team limit: the lobby's seats are the section of the map for this team limit
    /// (MAP-01-15, `0x0098FD20`).
    pub(super) team_limit: u8,
}

impl MpStart {
    /// The human owners, ascending.
    pub(super) fn humans(&self) -> Vec<u16> {
        self.heroes.keys().copied().collect()
    }
}

/// How a free game ended for the human player.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeOutcome {
    Won,
    Lost,
}

impl FreeOutcome {
    pub fn name(self) -> &'static str {
        match self {
            FreeOutcome::Won => "won",
            FreeOutcome::Lost => "lost",
        }
    }
}

/// The first owner a computer player gets (the human is [`play::HERO_OWNER`]).
const FIRST_AI_OWNER: u16 = 2;

/// The versus maps as the single game lists them: they take computer players (a lobby's computer
/// seats play them too), which the screen otherwise offers on the co-op maps only. A map with a
/// start whose label names no one race ("Humans/Trolls", "Northern Dark Side") is left out: a
/// computer there is seated as the human fallback and cannot play it
/// (RESTORE-02-33).
fn solo_versus(mut maps: Vec<MapEntry>) -> Vec<MapEntry> {
    maps.retain(|m| m.seats.iter().all(|s| s.one_race));
    for m in &mut maps {
        m.coop = true;
    }
    maps
}

impl FreeStart {
    /// The monument kind each seat's chosen race plays from, in seat order (FACTION-02-4):
    /// `None` for a seat that keeps its own race, or a closed one.
    pub(super) fn chosen_kinds(
        &self,
        mods: &[sf_game::rts::substitute::ModMonument],
    ) -> Vec<Option<u16>> {
        self.chosen
            .iter()
            .zip(&self.setup.slots)
            .map(|(race, kind)| {
                let race = (*kind != SlotKind::Closed).then_some(*race).flatten()?;
                sf_game::rts::substitute::monument_of_race(race, mods)
            })
            .collect()
    }

    /// The computer players: `(owner, seat)` in seat order, owners from 2.
    pub(super) fn computers(&self) -> Vec<(u16, &SeatInfo)> {
        // A multiplayer game: humans hold owners 1..n (the lobby's), the computer seats take the
        // owners after them in seat order (section 4 of the brief, MP-01-19).
        let mut owner = self
            .mp
            .as_ref()
            .and_then(|m| m.owners.iter().copied().max())
            .map_or(FIRST_AI_OWNER, |top| top.max(1) + 1);
        let mut out = Vec::new();
        for (kind, seat) in self.setup.slots.iter().zip(&self.seats) {
            if *kind == SlotKind::Computer {
                out.push((owner, seat));
                owner += 1;
            }
        }
        out
    }

    /// The level the computer player `owner` plays at (0 Easy ..= 3 Extreme, AI-02-05): its
    /// seat's own, else the screen's difficulty.
    pub(super) fn level_of(&self, owner: u16) -> u8 {
        let mut computers = self
            .setup
            .slots
            .iter()
            .zip(0..self.seats.len())
            .filter(|(kind, _)| **kind == SlotKind::Computer)
            .map(|(_, i)| i);
        self.computers()
            .iter()
            .map(|(o, _)| (*o, computers.next()))
            .find(|(o, _)| *o == owner)
            .and_then(|(_, seat)| seat)
            .and_then(|i| self.setup.levels.get(i).copied())
            .unwrap_or(self.setup.difficulty)
            .min(3)
    }

    /// A multiplayer game's human seats other than owner 1's: `(owner, seat)` in owner order.
    /// Owner 1's avatar is built by the loader's own start, as the single game's human is.
    pub(super) fn other_humans(&self) -> Vec<(u16, &SeatInfo)> {
        let Some(mp) = self.mp.as_ref() else {
            return Vec::new();
        };
        let mut out: Vec<(u16, &SeatInfo)> = mp
            .owners
            .iter()
            .zip(&self.seats)
            .filter(|(owner, _)| **owner > 1 && mp.heroes.contains_key(owner))
            .map(|(owner, seat)| (*owner, seat))
            .collect();
        out.sort_by_key(|(owner, _)| *owner);
        out
    }

    /// The seat of `owner` in a multiplayer game.
    pub(super) fn seat_of(&self, owner: u16) -> Option<&SeatInfo> {
        let mp = self.mp.as_ref()?;
        let at = mp.owners.iter().position(|o| *o == owner)?;
        self.seats.get(at)
    }

    /// The engine's difficulty byte of this free game (RACE-01-18, `World::difficulty`), mapped by
    /// effect **[inferred]**: less enemies -> 1 (the player's base hit chance 90), normal -> 0 (no
    /// change), more enemies -> 2 (owner-0 strength +30 %), Extreme (ours) -> 2. The host sends the
    /// combo's index unchanged (`0x00994C60`, `0x005FD8B0`), but the index-to-label order is not
    /// established (RACE-01-18).
    pub(super) fn engine_difficulty(&self) -> u8 {
        match self.setup.difficulty {
            0 => 1,
            1 => 0,
            _ => 2,
        }
    }

    /// A single game on a versus map started alone (solo versus, RESTORE-02-33): each playing
    /// seat's team as the engine's clan byte (the seat's team - 1, MAP-01-15: the lobby's
    /// `team_bytes` rule). Empty for a lobby (its clans come from its seats), a co-op map and a
    /// game without section teams.
    pub(super) fn solo_clans(&self) -> Vec<(u16, u8)> {
        if self.mp.is_some() {
            return Vec::new();
        }
        let mut out = Vec::new();
        if let Some(at) = self.setup.slots.iter().position(|k| *k == SlotKind::Human) {
            if let Some(seat) = self.seats.get(at) {
                if seat.team >= 1 {
                    out.push((crate::play::HERO_OWNER, seat.team - 1));
                }
            }
        }
        for (owner, seat) in self.computers() {
            if seat.team >= 1 {
                out.push((owner, seat.team - 1));
            }
        }
        out
    }

    /// The human's seat (a multiplayer game: owner 1's, whose avatar the loader's start builds
    /// on every peer).
    pub(super) fn human_seat(&self) -> Option<&SeatInfo> {
        if self.mp.is_some() {
            return self.seat_of(1);
        }
        self.setup
            .slots
            .iter()
            .position(|k| *k == SlotKind::Human)
            .and_then(|i| self.seats.get(i))
    }
}

/// A figure slot of the engine's figure table that is in use and not dead or reserved
/// (`0x005BE4D0`: the owner field is set and the flags `0x8 | 0x2` are clear).
fn alive(figure: &sf_game::Figure) -> bool {
    !figure.is_free() && figure.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) == 0
}

/// The engine's defeat test for a clan (`0x0096780E`): defeated unless the clan holds a
/// bindstone (its owned-object list has an entry of kind `0x301`, which is the bindstone kind,
/// [`sf_game::rts::monument::Monument::is_bindstone`]) or owns a living figure.
pub(super) fn defeated(world: &sf_game::World, clan: u16) -> bool {
    let holds_bindstone = world
        .rts
        .monuments
        .values()
        .any(|m| m.owner == clan && m.is_bindstone());
    !holds_bindstone && !world.figures().any(|(_, f)| f.owner == clan && alive(f))
}

/// Whether a neutral figure (owner 0) that is alive or reserved, not a tower's shooter (flag
/// bit 17), is hostile to the clan: the figure part of the engine's win test (`0x0096797A`;
/// hostility `0x006FE888`: for an owner-0 figure the relation of the clan's side to the
/// figure's race, here [`sf_game::World::enemies`] against the clan's avatar). `None` when the
/// clan has no avatar to judge from. The other half, the neutral hostile **buildings** of the
/// `0x34`-stride table (`0x006DA390`), is [`sf_game::World::hostile_neutral_building`] (r48,
/// `0x34` = the 52-byte building record) and needs no avatar.
fn hostile_neutral_alive(world: &sf_game::World, clan: u16) -> Option<bool> {
    let buildings = world.hostile_neutral_building(clan);
    let avatar = world
        .avatar_of(clan)
        .and_then(|i| world.figure(i))
        .filter(|f| !f.is_free())?;
    Some(
        buildings
            || world.figures().any(|(_, f)| {
                !f.is_free()
                    && f.owner == 0
                    && (alive(f) || f.flags & figure_flags::RESERVED_ONLY != 0)
                    && f.flags & figure_flags::TOWER == 0
                    && world.enemies(avatar, f)
            }),
    )
}

/// The end check of a free game, the engine's per-tick rule (`0x005862B0`, run while neither
/// end flag is set): the local clan is defeated ([`defeated`]) or, if not, has won when no
/// hostile neutral remains ([`hostile_neutral_alive`]). **Ours, unverified:** the win test arms
/// only once a hostile neutral has been seen alive (`armed`), because the sim, unlike the
/// engine's spawn scripts, can start a map with none, which would be an instant win.
///
/// A lobby's game adds the engine's **team win** (`0x00593E30`, UI-01-66): the local team has won
/// once every other team is out, whether or not a hostile creature is left - a versus map
/// (`map\lan`, MP-01-20b) has no hostile neutral for the free game's own test, so this rule is
/// what ends it. It runs only where the lobby named teams (`World::player_clans`, MP-02-01, the
/// networked game's seat table); the single free game keeps the engine's own check and nothing
/// else.
pub fn free_game_outcome(
    world: &sf_game::World,
    human: u16,
    armed: &mut bool,
) -> Option<FreeOutcome> {
    if defeated(world, human) {
        return Some(FreeOutcome::Lost);
    }
    // A lobby's game: the local team's win (0x00593E30).
    if !world.player_clans.is_empty() && team_win(world, human) {
        *armed = true;
        return Some(FreeOutcome::Won);
    }
    // The win test's player half (0x0096797A, MP-02-04): another live player hostile to the
    // local player by clan blocks the win - a team-mate never does. A live enemy player arms
    // the test like a hostile neutral does: a versus map (`map\lan`) has no hostile neutral,
    // and its win is the last enemy team's fall (MP-02-04).
    if world.hostile_player_alive(human) {
        *armed = true;
        return None;
    }
    match hostile_neutral_alive(world, human) {
        Some(true) => *armed = true,
        Some(false) if *armed => return Some(FreeOutcome::Won),
        _ => {}
    }
    None
}

/// Every player of the game, ascending: the lobby's owners (`World::player_clans`, MP-02-01), the
/// computer seats ([`sf_game::World::computer_seats`]) and the local player - each only when it
/// took part (a player record, a hero record or an avatar), so a closed seat the lobby still
/// carries a team byte for is not a player that has to fall.
fn game_players(world: &sf_game::World, human: u16) -> std::collections::BTreeSet<u16> {
    let took_part = |owner: u16| {
        world.player_stats.get(owner).is_some()
            || world.xp.hero(owner).is_some()
            || world.avatar_of(owner).is_some()
    };
    let mut out: std::collections::BTreeSet<u16> = world
        .player_clans
        .keys()
        .copied()
        .filter(|owner| took_part(*owner))
        .collect();
    out.extend(world.computer_seats().keys().copied());
    if human != 0 && took_part(human) {
        out.insert(human);
    }
    out
}

/// The players as the engine's team routine sees them (`0x00593E30`): the lobby's team byte
/// for a seat in a team, and for a player without one a team of its own outside the engine's
/// four slots.
fn team_rows(world: &sf_game::World, human: u16) -> Vec<sf_ui::TeamPlayer> {
    let mut alone = sf_ui::endgame::TEAM_SLOTS;
    game_players(world, human)
        .into_iter()
        .map(|owner| {
            let team = world.player_clans.get(&owner).copied().unwrap_or_else(|| {
                alone = alone.saturating_add(1);
                alone
            });
            sf_ui::TeamPlayer {
                owner,
                team,
                out: defeated(world, owner),
            }
        })
        .collect()
}

/// Whether the local player's **team** has won (`0x00593E30`, UI-01-66): at least one other team
/// took part and every player of another clan is out ([`defeated`], `0x0096780E`, which the
/// engine's per-player scan applies; a team is out when all its members are, MP-02-04). A player
/// who left the game holds nothing and is out, so the last one standing has won, as in the engine
/// (a team slot without a row goes to state 3, `0x00593C40`). The
/// engine's team routine reads the network's per-player "still in" word (`0x009698B1`: any owned
/// object or a live figure) and keeps its own latch at `+0x4FC`/`+0x501` (state 1 playing, 2 won,
/// 3 out); the free game's out test is the one used here, so a team that still holds a bindstone
/// can come back and is not out.
fn team_win(world: &sf_game::World, human: u16) -> bool {
    let my_clan = world.clan_of(human);
    let mut others = 0usize;
    for owner in game_players(world, human) {
        if owner == human || world.clan_of(owner) == my_clan {
            continue;
        }
        others += 1;
        if !defeated(world, owner) {
            return false;
        }
    }
    others > 0
}

/// The map directory of the free game in the first root that has it.
fn map_dir(roots: &[PathBuf]) -> Option<PathBuf> {
    // A root's loose folder, else its `map.ofpak` unpacked into the cache (the pack's lower case
    // file names).
    sf_mod::MapSources::new(roots).folder_of("map/lanfreegame")
}

/// The race a start marker's label names: the engine's six by their label ids (1048..=1056), else
/// a mod race whose race row (2022 `StringID`) carries that text id (RACE-NEW: a mod map labels
/// its markers with the race's own name), else human as before.
pub(super) fn seat_race(db: Option<&sf_data::Database>, label_id: u16) -> u8 {
    named_race(db, label_id).unwrap_or(1)
}

/// The one race a start marker's label names, `None` for any other text ([`seat_race`]).
fn named_race(db: Option<&sf_data::Database>, label_id: u16) -> Option<u8> {
    if let Some(race) = sf_ui::freegame::race_of_label(label_id) {
        return Some(race);
    }
    db.and_then(|db| db.table(2022))
        .and_then(|t| {
            t.iter()
                .find(|r| r.u16("StringID") == Some(label_id))
                // `CreoID` is a byte in 2022 (its neighbour DayVisRange is the next byte): read
                // one byte, never a word across the two (round 25: a word read returned
                // CreoID + DayVisRange << 8 and seated the wrong race).
                .and_then(|r| r.u8("CreoID"))
        })
        .map(u16::from)
        .filter(|race| *race != 0)
        .and_then(|race| u8::try_from(race).ok())
}

/// The text id a race's row of the race table names it by (2022 `StringID` of its `CreoID`).
fn race_label(db: Option<&sf_data::Database>, race: u8) -> Option<u16> {
    db?.table(2022)?
        .iter()
        .find(|r| r.u8("CreoID") == Some(race))
        .and_then(|r| r.u16("StringID"))
        .filter(|id| *id != 0)
}

/// The enabled mod races that play from a monument of their own (FACTION-02-4), in race order.
pub(super) fn mod_races(
    catalogs: &crate::play::Catalogs,
) -> Vec<sf_game::rts::substitute::ModMonument> {
    let db = catalogs.database.as_deref();
    catalogs
        .rts
        .as_deref()
        .map(|c| sf_game::rts::substitute::mod_monuments(c, |race| race_label(db, race)))
        .unwrap_or_default()
}

/// The Race column's list (FACTION-02-4): the six shipped races in the engine's numbering, named
/// by their start-label texts (1048..=1053), then each mod race by its own name.
pub(super) fn race_choices(
    db: Option<&sf_data::Database>,
    mods: &[sf_game::rts::substitute::ModMonument],
) -> Vec<(u8, String)> {
    let text = |id: u16| {
        db.and_then(|db| db.text(id, sf_data::language::text_language()))
            .unwrap_or_default()
    };
    let mut out: Vec<(u8, String)> = (1..=6u8)
        .map(|race| {
            let label = (1048..=1053u16)
                .find(|l| sf_game::rts::substitute::label_race(*l) == Some(race))
                .unwrap_or(1048);
            (race, text(label))
        })
        .collect();
    for m in mods {
        let name = m
            .label
            .map(text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("#{}", m.race));
        out.push((m.race, name));
    }
    out
}

/// Read the list: one entry per `.map` of `dir`, in file-name order.
fn read_entries(
    dir: &Path,
    db: Option<&sf_data::Database>,
    tables: &sf_game::campaign::CampaignTables,
) -> Vec<MapEntry> {
    let Ok(read) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = read
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map")))
        .collect();
    paths.sort_by_key(|p| p.to_string_lossy().to_lowercase());
    let mut out = Vec::new();
    for path in paths {
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            continue;
        };
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        let lightmap = doc.views.lightmap.as_ref();
        let markers = lightmap.and_then(|l| l.markers.as_ref());
        // The seats (MAP-01-15): a versus map's sections by team limit (key 0, 1, 2 = 2, 3, 4
        // teams, the groups are the teams), or the free game's list (key 3). The map's own list
        // is the first section it has (2 teams when present), else the free game's list.
        let mut teams: [Vec<Vec<SeatInfo>>; 3] = Default::default();
        if let Some(sections) = markers.and_then(|m| m.sections()) {
            if sections.free_game.is_empty() {
                for team_limit in 2..=4usize {
                    if let Some(section) = sections.section(team_limit) {
                        if let Some(slot) = teams.get_mut(team_limit - 2) {
                            *slot = section
                                .iter()
                                .enumerate()
                                .map(|(team, group)| {
                                    let team = u8::try_from(team + 1).unwrap_or(1);
                                    group
                                        .iter()
                                        .map(|k| seat_info(db, k, team))
                                        .collect::<Vec<_>>()
                                })
                                .collect();
                        }
                    }
                }
            }
        }
        let seats: Vec<SeatInfo> = if let Some(section) = teams.iter().find(|s| !s.is_empty()) {
            section.iter().flatten().cloned().collect()
        } else {
            markers
                .map(|m| m.seats().into_iter().map(|k| seat_info(db, k, 0)).collect())
                .unwrap_or_default()
        };
        // The marker records' two tags are the engine's "Faction" and "LevelRange" strings
        // (the same on every record of a map).
        let tags = lightmap
            .and_then(|l| l.markers.as_ref())
            .and_then(|m| m.seats().first().copied())
            .map(|k| (k.variant.clone(), k.section.clone()))
            .unwrap_or_default();
        let preview = lightmap.and_then(|l| {
            // The raster is a 24-bit D3D surface, its bytes B, G, R (MAP-01-11). Its empty
            // colour is the engine's blue (0, 0, 100) - bytes (100, 0, 0) - in every corner: the
            // preview leaves those texels (and the anti-aliased rim within 6 of it) transparent.
            let rgba: Vec<u8> = l
                .pixels
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|c| {
                    let [b, g, r] = *c;
                    // The raster's empty colour and its rim: dark blue.
                    let empty = g <= 30 && r <= 30 && (60..=140).contains(&b);
                    [r, g, b, if empty { 0 } else { 255 }]
                })
                .collect();
            sf_ui::assets::Texture::from_rgba(u32::from(l.width), u32::from(l.height), rgba)
                .map(std::sync::Arc::new)
        });
        out.push(MapEntry {
            title: sf_ui::freegame::title_of_stem(&stem),
            stem: stem.clone(),
            side: doc.map_size().unwrap_or(0),
            faction: tags.0,
            level_range: tags.1,
            // A map with a free game list shows the free game's info (UI-01-66).
            versus_size: lightmap
                .and_then(|l| l.markers.as_ref())
                .and_then(|m| m.sections())
                .filter(|s| s.free_game.is_empty())
                .and_then(|s| s.versus_size()),
            seats,
            preview,
            // A map table 2052 does not list runs the coop platform (6666): a coop map
            // (CAMPAIGN-01-03b); the lobby closes its computer seats by default (owner 11-20).
            coop: sf_ui::freegame::is_coop_map(&stem, tables),
            race_starts: sf_game::rts::substitute::has_race_starts(&doc),
            teams,
        });
    }
    out
}

/// The folders with the active mods' maps of `folder` (a `map\<folder>` under the mod), `(mod id,
/// the folder)`: the folder mods' own folders in load order, then each packed mod's (an `.ofpak`
/// read through `MapSources` and unpacked to the cache; the mod's id is the pack's file name).
fn mod_map_sources(set: &sf_mod::ModSet, folder: &str) -> Vec<(String, PathBuf)> {
    let mut sources: Vec<(String, PathBuf)> = Vec::new();
    for (id, root) in set.named_loose_roots() {
        let mod_dir = root.join("map").join(folder);
        if mod_dir.is_dir() {
            sources.push((id, mod_dir));
        }
    }
    for pack in set.package_paths() {
        let id = pack
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Some(mod_dir) =
            sf_mod::MapSources::new(std::slice::from_ref(&pack)).folder_of(&format!("map/{folder}"))
        {
            sources.push((id, mod_dir));
        }
    }
    sources
}

/// The free game's predefined avatars, in the engine's order: `pdm_01..10`, or the `p` variants
/// (`PDM_%02dp.des`) when the Phoenix features are on (FREEGAME-R60).
pub(super) fn free_game_templates<'a>(
    keys: impl Iterator<Item = &'a str>,
    phoenix: bool,
) -> Vec<String> {
    let mut out: Vec<String> = keys
        .filter(|k| {
            k.strip_prefix("pdm_").is_some_and(|rest| {
                let digits = rest.trim_end_matches('p');
                digits.len() == 2
                    && digits.bytes().all(|b| b.is_ascii_digit())
                    && (rest.len() == 3) == phoenix
            })
        })
        .map(str::to_string)
        .collect();
    out.sort();
    out
}

/// The text ids (chunk 2016) of the ten multiplayer heroes' names `PDM_01..10`, in order. The
/// `.des` files carry the German name as a literal; the game's own text has one entry per
/// language, so the shown name follows the install language. Ids `0x5ECD..0x5ED8` hold the
/// heroes' unit names (Borosh, Keshar, Gerask, Malin, Cera, Aeron, Blackblade, Ktena, Amyo,
/// Mirelle); `0x5ED1` and `0x5ED7` are unused German-only variants. The pairing with the
/// `.des` numbers is **inferred** from the names and the items (FREEGAME-R60).
const FREE_HERO_NAME_TEXTS: [u16; 10] = [
    0x5ECD, 0x5ECE, 0x5ECF, 0x5ED0, 0x5ED2, 0x5ED3, 0x5ED4, 0x5ED5, 0x5ED6, 0x5ED8,
];

/// The localized name of the free game's predefined hero `stem` (`pdm_NN[p]`), or `fallback` (the
/// `.des` literal) when the text table has none.
pub(super) fn free_hero_name(
    db: Option<&sf_data::database::Database>,
    stem: &str,
    fallback: &str,
) -> String {
    let number = stem
        .strip_prefix("pdm_")
        .map(|rest| rest.trim_end_matches('p'))
        .and_then(|digits| digits.parse::<usize>().ok())
        .and_then(|n| n.checked_sub(1));
    number
        .and_then(|i| FREE_HERO_NAME_TEXTS.get(i).copied())
        .zip(db)
        .and_then(|(id, db)| db.text(id, sf_data::language::text_language()))
        .filter(|t| !t.trim().is_empty())
        .unwrap_or_else(|| fallback.to_string())
}

/// The script platform of a map table 2052 does not list (0x0066CE80: the lookup falls back to
/// 0x1A0A): every Coop map of the free game runs `script\p6666\` (FREEGAME-01-02).
pub(super) const UNLISTED_MAP_PLATFORM: u32 = sf_scriptapi::loader::UNLISTED_MAP_PLATFORM;

/// The map object type of a creep camp (`SpawnCamp`, the type word 0x9ED that 0x0069AF70 collects).
const SPAWN_CAMP_OBJECT: u16 = 0x9ED;

/// The first camp's clan (0x008CEC50 counts the clans from 2) and the last one allowed (its
/// assert "iClanId + i <= 27": at most 26 camps; the clans 28.. are the players', `AiHelper.lua`).
const FIRST_CAMP_CLAN: u32 = 2;
const LAST_CAMP_CLAN: u32 = 27;

/// One creep camp of a free-game map (FREEGAME-01-02): its cell and its spawn group (the row of
/// `GdsRtsCoopSpawnGroups.lua`; the object's xdata key 0x34, the `0x1D` record's word at +12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct CoopCamp {
    pub x: u16,
    pub y: u16,
    pub group: u16,
}

/// The map's creep camps in the engine's order: the cells row by row (0x0069AF70 walks y, then
/// x, and keeps the cells whose object is a camp).
pub(super) fn coop_camps(doc: &sf_map::MapDocument) -> Vec<CoopCamp> {
    let mut camps: Vec<CoopCamp> = doc
        .views
        .world_objects
        .iter()
        .filter(|o| o.object_type == SPAWN_CAMP_OBJECT)
        .map(|o| CoopCamp {
            x: o.id_low,
            y: o.id_high,
            group: o.v34.unwrap_or(0),
        })
        .collect();
    camps.sort_by_key(|c| (c.y, c.x));
    camps
}

/// The coop spawn factors for `players` human players (1..=3): the map's chunk `0x3B` (read by
/// 0x0069D040: for 1, 2 and 3 players four floats each), handed to `SetCoopSpawnParams` as
/// (MaxClanSize, InitSpawn, BeginWave, SpawnDelay). `None` when the map has no such chunk.
pub(super) fn coop_spawn_factors(doc: &sf_map::MapDocument, players: u8) -> Option<[f32; 4]> {
    let chunk = doc.chunks.iter().find(|c| c.id == 0x3B)?;
    let row = usize::from(players.clamp(1, 3) - 1);
    let mut out = [0.0f32; 4];
    for (k, slot) in out.iter_mut().enumerate() {
        let at = (row * 4 + k) * 4;
        let bytes: [u8; 4] = chunk.payload.get(at..at + 4)?.try_into().ok()?;
        *slot = f32::from_le_bytes(bytes);
    }
    Some(out)
}

/// The script the engine runs when a single-player map's coop spawn comes due (0x008CEC50, event
/// 0x32): `SetCoopSpawnParams` with the map's factors for the player count, then
/// `RtsCoopSpawnNT(skill, players, clan, x, y, group)` once per camp, the clans counted from 2.
/// Empty without camps or factors.
pub(super) fn coop_spawn_script(
    camps: &[CoopCamp],
    factors: Option<[f32; 4]>,
    skill: u8,
    players: u8,
) -> String {
    let Some([max_clan, init, wave, delay]) = factors else {
        return String::new();
    };
    if camps.is_empty() {
        return String::new();
    }
    let mut src = format!("SetCoopSpawnParams({max_clan:?}, {init:?}, {wave:?}, {delay:?})\n");
    for (camp, clan) in camps.iter().zip(FIRST_CAMP_CLAN..=LAST_CAMP_CLAN) {
        src.push_str(&format!(
            "RtsCoopSpawnNT({skill}, {players}, {clan}, {}, {}, {})\n",
            camp.x, camp.y, camp.group
        ));
    }
    src
}

#[cfg(test)]
mod coop_spawn_tests {
    use super::{coop_camps, coop_spawn_factors, coop_spawn_script, CoopCamp};

    #[test]
    fn the_script_sets_the_factors_then_spawns_each_camp_under_its_clan() {
        let camps = [
            CoopCamp {
                x: 70,
                y: 238,
                group: 7,
            },
            CoopCamp {
                x: 401,
                y: 245,
                group: 8,
            },
        ];
        let src = coop_spawn_script(&camps, Some([1.0, 1.0, 1.0, 1.0]), 1, 1);
        assert_eq!(
            src,
            "SetCoopSpawnParams(1.0, 1.0, 1.0, 1.0)\nRtsCoopSpawnNT(1, 1, 2, 70, 238, 7)\nRtsCoopSpawnNT(1, 1, 3, 401, 245, 8)\n"
        );
        assert!(coop_spawn_script(&camps, None, 1, 1).is_empty());
        assert!(coop_spawn_script(&[], Some([1.0; 4]), 1, 1).is_empty());
        // At most 26 camps get a clan (2..=27).
        let many = vec![
            CoopCamp {
                x: 1,
                y: 1,
                group: 1
            };
            30
        ];
        assert_eq!(
            coop_spawn_script(&many, Some([1.0; 4]), 0, 1)
                .lines()
                .count(),
            27
        );
    }

    /// Over the install: Coop_02_light's twelve camps in row order, and its factors for one, two
    /// and three players (chunk 0x3B).
    #[test]
    fn coop_02_lights_camps_and_factors() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            return;
        };
        let path = std::path::PathBuf::from(install)
            .join("map")
            .join("lanfreegame")
            .join("Coop_02_light.map");
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            return;
        };
        let camps = coop_camps(&doc);
        assert_eq!(camps.len(), 12);
        assert!(camps
            .iter()
            .zip(camps.iter().skip(1))
            .all(|(a, b)| (a.y, a.x) <= (b.y, b.x)));
        assert!(camps.contains(&CoopCamp {
            x: 70,
            y: 238,
            group: 7
        }));
        assert_eq!(coop_spawn_factors(&doc, 1), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(coop_spawn_factors(&doc, 3), Some([1.5, 2.0, 0.7, 0.6]));
    }
}

/// The team outcome (MP-02-04, brief P5's proof): two allied seats win together when the
/// last enemy player falls, on a versus map with no hostile neutral at all.
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod team_outcome_tests {
    use super::{free_game_outcome, hostile_neutral_alive, FreeOutcome};
    use sf_game::battle::{BattleRules, RaceBattle, Standing};
    use sf_game::{Cell, Figure, JobTable, MapGrid, World};

    fn avatar(owner: u16, x: u16) -> Figure {
        let mut f = Figure {
            owner,
            race: 1,
            cell: Cell::new(x, 10),
            destination: Cell::new(x, 10),
            ..Figure::default()
        };
        f.job.task = sf_game::figure::KIND_AVATAR;
        f
    }

    /// A neutral owner-0 monster of race 2 at `x` (a free-game map's creature).
    fn creature(x: u16) -> Figure {
        Figure {
            owner: 0,
            race: 2,
            cell: Cell::new(x, 10),
            destination: Cell::new(x, 10),
            ..Figure::default()
        }
    }

    fn battle() -> BattleRules {
        BattleRules::from_rows(
            &[
                (
                    0,
                    RaceBattle {
                        faction: 0,
                        ..RaceBattle::default()
                    },
                ),
                (
                    1,
                    RaceBattle {
                        faction: 1,
                        ..RaceBattle::default()
                    },
                ),
                (
                    2,
                    RaceBattle {
                        faction: 2,
                        ..RaceBattle::default()
                    },
                ),
            ],
            &[
                ((1, 1), 100),
                ((1, 2), -100),
                ((2, 1), -100),
                // `standing_of` reads from race 0 (the avatar's race) to the figure's.
                ((0, 2), -100),
                ((0, 0), 100),
            ],
        )
    }

    #[test]
    fn two_allied_seats_win_together_when_the_enemy_team_falls() {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.set_battle_rules(battle());
        w.set_free_game(true);
        // Owners 1 and 2 are team 1, owner 3 is team 2 (the lobby's seat table).
        w.set_clan(1, 1);
        w.set_clan(2, 1);
        w.set_clan(3, 2);
        // The seat build's player records (a closed seat gets none, `game_players`).
        for owner in [1u16, 2, 3] {
            w.start_player_stats(owner);
        }
        w.insert(1, avatar(1, 10));
        w.insert(2, avatar(2, 12));
        w.insert(3, avatar(3, 40));
        let (mut armed_1, mut armed_2) = (false, false);
        assert_eq!(free_game_outcome(&w, 1, &mut armed_1), None);
        assert_eq!(free_game_outcome(&w, 2, &mut armed_2), None);
        assert!(armed_1 && armed_2, "a live enemy player arms the win test");
        w.deal_damage(1, 3, u16::MAX);
        for _ in 0..4 {
            w.step(&mut sf_game::GridPlanner);
        }
        assert_eq!(
            free_game_outcome(&w, 1, &mut armed_1),
            Some(FreeOutcome::Won),
            "seat 1 wins"
        );
        assert_eq!(
            free_game_outcome(&w, 2, &mut armed_2),
            Some(FreeOutcome::Won),
            "its team-mate wins with it"
        );
        assert_eq!(
            free_game_outcome(&w, 3, &mut false),
            Some(FreeOutcome::Lost),
            "the enemy team is out"
        );
    }

    /// SIM-27 (0x00593E30, UI-01-66): a lobby's game is won by its **team** rule when the last
    /// enemy team falls, even with a hostile creature still alive - the free game's own win test
    /// (0x0096797A) waits for the creatures, and a versus map has none, so this rule is what ends
    /// it. A single game keeps the free game's test: the same world without teams is not won
    /// while the creature stands.
    #[test]
    fn a_lobby_game_is_won_when_the_last_enemy_team_falls_even_with_a_creature_left() {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        w.set_battle_rules(battle());
        w.set_free_game(true);
        w.set_clan(1, 1);
        w.set_clan(2, 2);
        for owner in [1u16, 2] {
            w.start_player_stats(owner);
        }
        w.insert(1, avatar(1, 10));
        w.insert(2, avatar(2, 20));
        w.insert(3, creature(30));
        assert_eq!(
            w.standing_of(1, w.figure(3).unwrap()),
            Standing::Hostile,
            "the creature is a hostile neutral"
        );
        // Alive, the enemy player blocks the win.
        let mut armed = false;
        assert_eq!(free_game_outcome(&w, 1, &mut armed), None);
        w.deal_damage(1, 2, u16::MAX);
        for _ in 0..4 {
            w.step(&mut sf_game::GridPlanner);
        }
        assert_eq!(
            hostile_neutral_alive(&w, 1),
            Some(true),
            "the creature still stands: the free game's own test would not win"
        );
        assert_eq!(
            free_game_outcome(&w, 1, &mut armed),
            Some(FreeOutcome::Won),
            "the team rule wins the lobby's game"
        );
        // The same world with no teams (a single game) is not won while the creature lives.
        w.player_clans.clear();
        let mut solo_armed = false;
        assert_eq!(free_game_outcome(&w, 1, &mut solo_armed), None);
        w.deal_damage(1, 3, u16::MAX);
        for _ in 0..4 {
            w.step(&mut sf_game::GridPlanner);
        }
        assert_eq!(
            free_game_outcome(&w, 1, &mut solo_armed),
            Some(FreeOutcome::Won),
            "the single game's own win test: the creature is gone and the test was armed"
        );
        // A closed seat the lobby still carries a team byte for is no player that has to fall:
        // two humans of one team with two closed seats of another are not "the last team" at the
        // start (they would be an instant win).
        let mut closed = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        closed.set_battle_rules(battle());
        closed.set_free_game(true);
        for (owner, clan) in [(1u16, 0u8), (2, 0), (3, 1), (4, 1)] {
            closed.set_clan(owner, clan);
        }
        for owner in [1u16, 2] {
            closed.start_player_stats(owner);
        }
        closed.insert(1, avatar(1, 10));
        closed.insert(2, avatar(2, 12));
        assert_eq!(
            free_game_outcome(&closed, 1, &mut false),
            None,
            "closed seats are not an enemy team"
        );
    }
}

#[cfg(test)]
mod template_tests {
    use super::{free_game_templates, free_hero_name};

    #[test]
    fn a_missing_text_table_keeps_the_des_name() {
        assert_eq!(
            free_hero_name(None, "pdm_03p", "Glaubensritter"),
            "Glaubensritter"
        );
        assert_eq!(free_hero_name(None, "pdc_01", "X"), "X");
    }

    #[test]
    fn free_game_uses_the_multiplayer_family() {
        let keys = [
            "pdc_01", "pdc3_01p", "pdm_02", "pdm_01", "pdm_01p", "pds_01",
        ];
        assert_eq!(
            free_game_templates(keys.iter().copied(), false),
            ["pdm_01", "pdm_02"]
        );
        assert_eq!(free_game_templates(keys.iter().copied(), true), ["pdm_01p"]);
    }
}

impl Shell {
    /// MainMenu -> free game: the newest character save is the hero and the free-game screen
    /// opens; without one the creation screen does (owner 2026-12-02, UI-01-327).
    pub(super) fn open_free_game_hero(&mut self) -> R<()> {
        self.free_ui = None;
        self.avatar = None;
        self.imported = false;
        self.import_carry = None;
        self.start_template = None;
        match self.newest_free_game_character() {
            Some(carry) => {
                self.note(format!(
                    "free game: the newest character, {} from {}",
                    carry.choice.name,
                    carry.source.display()
                ));
                self.avatar = Some(carry.choice.clone());
                self.imported = true;
                self.import_carry = Some(std::sync::Arc::new(carry));
                self.open_free_game()
            }
            None => {
                self.note("free game: no character save, the creation screen");
                self.open_creator()
            }
        }
    }

    /// The newest character save of OpenForce's own folder and the import folders. A scenario
    /// run reads its own save root alone (it starts empty, so the run goes to the creation
    /// screen on every machine) unless it asks for the import folders too
    /// (`set freegame_saves sources`).
    fn newest_free_game_character(&self) -> Option<crate::saves::ImportedAvatar> {
        let mut dirs: Vec<std::path::PathBuf> = self.char_save_dir().into_iter().collect();
        if let Some(root) = dirs.first().and_then(|d| d.parent()) {
            dirs = vec![root.to_path_buf()];
        }
        if self.options.run_dir.is_none() || self.options.mp.character_sources {
            dirs.extend(self.import_dirs());
        }
        let mut found = None;
        crate::saves::newest_character_save(&dirs, |path| {
            found = crate::saves::import_from_file(path);
            found.is_some()
        })?;
        found
    }

    /// MainMenu -> the free-game screen over the install's maps and heroes.
    pub(super) fn open_free_game(&mut self) -> R<()> {
        let Some(boot) = self.boot.as_ref() else {
            return Err(err(ErrorKind::Schema, "the free game opens after boot"));
        };
        // The install's list is the shipped one (the unpacked corpus lacks the developer map).
        let mut roots = vec![self.options.install.clone()];
        roots.extend(self.options.corpus.clone());
        let Some(dir) = map_dir(&roots) else {
            return Err(err(
                ErrorKind::Schema,
                "the install has no map\\lanfreegame folder",
            ));
        };
        if self.free_maps.is_empty() {
            // Table 2052's platforms: the lookup that tells a coop map from a listed one
            // (`is_coop_map`, CAMPAIGN-01-03b).
            let tables = boot
                .catalogs
                .database
                .as_deref()
                .map(sf_game::campaign::CampaignTables::from_database)
                .unwrap_or_default();
            let mut maps = read_entries(&dir, boot.catalogs.database.as_deref(), &tables);
            // The active mods' own free-game maps are their own group at the TOP of the list
            // (r60), in load order; a later map of the same name replaces an earlier one, and a
            // mod's map is listed under the mod's name. A folder mod's `map/lanfreegame` and a
            // packed mod's (its `.ofpak` read through `MapSources`, unpacked to the cache) count.
            let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
            self.free_map_dirs.clear();
            let sources = mod_map_sources(&set, "lanfreegame");
            let mut mod_maps: Vec<MapEntry> = Vec::new();
            for (id, mod_dir) in sources {
                for mut entry in read_entries(&mod_dir, boot.catalogs.database.as_deref(), &tables)
                {
                    entry.title = format!("{id}: {}", entry.title);
                    maps.retain(|m| m.stem != entry.stem);
                    mod_maps.retain(|m| m.stem != entry.stem);
                    self.free_map_dirs
                        .insert(entry.stem.clone(), mod_dir.clone());
                    mod_maps.push(entry);
                }
            }
            mod_maps.extend(maps);
            self.free_maps = mod_maps;
        }
        self.free_dir = Some(dir);
        // The scenario's unattended lobby lists the versus maps from the start.
        let unattended = self.options.mp.host || self.options.mp.join.is_some();
        // The restored-content option that adds the versus maps to the single game's list.
        let lan_maps = (unattended || self.versus_solo()).then(|| self.lan_map_entries());
        let Some(boot) = self.boot.as_ref() else {
            return Err(err(ErrorKind::Schema, "the free game opens after boot"));
        };
        // The free game's heroes: the `pdc_` family of `figure_template\predefined\` (PLAY-01-03
        // code 8); with the second add-on the add-on's `pdc3_` family (both side variants).
        // r60: the free game's own avatars are the multiplayer heroes `PDM_01..10` (`PDM_%02dp`
        // with the Phoenix features), not the campaign's `pdc_`/`pdc3_` hero (FREEGAME-R60).
        let templates = free_game_templates(
            boot.catalogs.predefined.keys().map(String::as_str),
            boot.addons.addon2,
        );
        let mut loader = self.asset_loader();
        let Some(boot) = self.boot.as_ref() else {
            return Err(err(ErrorKind::Schema, "the free game opens after boot"));
        };
        let mut list = self.free_maps.clone();
        let versus = lan_maps.clone().unwrap_or_default();
        list.extend(if unattended {
            versus
        } else {
            solo_versus(versus)
        });
        let panel = FreeGamePanel::new(
            &mut loader,
            &boot.strings,
            boot.addons,
            list,
            templates.clone(),
        )?;
        let panel_templates = templates;
        let mut panel = panel;
        // A scenario names its map for the single game too (the versus-solo option's maps are at
        // the end of a list no click reaches without scrolling).
        if let Some(stem) = self
            .options
            .mp
            .controls
            .then(|| self.options.mp.map.clone())
            .flatten()
        {
            panel.select_stem(&stem);
        }
        // The hero of the hero step, on the left of the lobby.
        panel.set_hero(self.avatar.as_ref().map(|a| {
            sf_ui::freegame::HeroInfo::new(
                &a.name,
                format!("{} {}", boot.strings.get(0x1149), a.level),
            )
        }));
        // Each ready-made hero's name and level, from its `.des` (kept, UI-01-327: the stage
        // shows the picked ready-made hero's lines when one is picked, `choose_first_ready_made`,
        // and the dev `--freegame` path and the sim tests pick it).
        let level_word = boot.strings.get(0x1149);
        let info: Vec<sf_ui::freegame::HeroInfo> = panel_templates
            .iter()
            .map(|stem| {
                boot.catalogs.predefined.get(stem).map_or(
                    sf_ui::freegame::HeroInfo::default(),
                    |h| {
                        sf_ui::freegame::HeroInfo::new(
                            free_hero_name(boot.catalogs.database.as_deref(), stem, &h.choice.name),
                            format!("{level_word} {}", h.choice.level),
                        )
                    },
                )
            })
            .collect();
        panel.set_template_info(info);
        panel.set_levels_built(sf_ai::offered_levels());
        // The Race column (FACTION-02-4): always there while a faction mod adds a race.
        panel.set_race_choices(race_choices(
            boot.catalogs.database.as_deref(),
            &mod_races(&boot.catalogs),
        ));
        // A screen opened again (back from the creation screen) keeps the player's choices.
        let kept = self.free_ui.as_ref().map(|ui| ui.panel.choices());
        let preview = match self.free_ui.take().and_then(|ui| ui.preview) {
            Some(preview) => Some(preview),
            None => self.make_preview(),
        };
        self.free_ui = Some(Box::new(FreeGameUi {
            panel,
            preview,
            lan_maps,
        }));
        if let Some(kept) = kept {
            if kept.net != sf_ui::freegame::NetMode::Single {
                self.free_game_network(kept.net);
            }
            if let Some(ui) = self.free_ui.as_mut() {
                ui.panel.restore(&kept);
            }
        }
        // The LAN lobby's name field shows the name this side would announce (UI-01-375, UI-01-374):
        // the stored Net.PlayerName, else OPENFORCE_MP_NAME, else the machine's user name
        // (`player` in a scenario run). A name typed before the creation screen stays.
        let shown_name = self.lobby_default_name();
        if let Some(ui) = self.free_ui.as_mut() {
            if ui
                .panel
                .field(sf_ui::freegame::Field::Name)
                .trim()
                .is_empty()
            {
                ui.panel
                    .set_field(sf_ui::freegame::Field::Name, &shown_name);
            }
        }
        self.enter(Phase::FreeGame);
        Ok(())
    }

    /// The screen as a window-sized image.
    pub(super) fn free_game_image(
        &mut self,
        view: Viewport,
    ) -> R<std::sync::Arc<sf_render::gpu::Frame>> {
        let Some((_, fonts)) = self.ui_fonts.as_ref() else {
            return Err(err(ErrorKind::Schema, "no screen fonts"));
        };
        let Some(ui) = self.free_ui.as_mut() else {
            return Err(err(ErrorKind::Schema, "no free-game screen"));
        };
        let frame = ui.panel.picture(fonts, view)?;
        // The 3-D hero goes over the stage's left, every frame (it is idle-animated).
        // A picked predefined avatar (`PDM_NN`) is shown instead of the hero step's: its head,
        // sex, school and the items its `.des` wears.
        let picked = ui.panel.template().map(str::to_string);
        if let (Some(rect), Some(preview), Some(boot)) = (
            ui.panel.avatar_rect(),
            ui.preview.as_mut(),
            self.boot.as_ref(),
        ) {
            let hero = picked
                .as_deref()
                .and_then(|stem| boot.catalogs.predefined.get(stem));
            let shown = match (hero, self.avatar.as_ref()) {
                (Some(h), _) => {
                    let worn = boot
                        .catalogs
                        .template_avatar(
                            h,
                            &free_hero_name(
                                boot.catalogs.database.as_deref(),
                                picked.as_deref().unwrap_or_default(),
                                &h.choice.name,
                            ),
                            sf_game::Cell::new(0, 0),
                        )
                        .map(|f| f.equipment);
                    preview.update(&h.choice, &boot.catalogs, worn.as_ref())
                }
                (None, Some(choice)) => preview.update(choice, &boot.catalogs, None),
                (None, None) => Ok(()),
            }
            .and_then(|()| preview.draw_patch(&frame, view, rect));
            match shown {
                Ok(patch) => self.image_patch = patch,
                Err(e) => {
                    eprintln!("spellforce: note: hero preview failed: {e}");
                    ui.preview = None;
                }
            }
        }
        Ok(frame)
    }

    pub(super) fn free_game_pointer(&mut self, viewport: (u32, u32), pressed: Option<bool>) {
        if pressed.is_some() && self.pending_banner_press() {
            return;
        }
        let view = Viewport::new(viewport.0.max(1), viewport.1.max(1));
        let (x, y) = view
            .to_canvas(self.cursor.0 as i32, self.cursor.1 as i32)
            .unwrap_or((-1, -1));
        let mut event = None;
        if let Some(ui) = self.free_ui.as_mut() {
            // One route through the tree: a move over a button with no hover skin damages
            // nothing, a press or release the one button (UI-TREE-04).
            match pressed {
                None => ui.panel.pointer_move(x, y),
                Some(true) => ui.panel.pointer_down(x, y),
                Some(false) => event = ui.panel.pointer_up(x, y),
            }
        }
        self.free_game_outcome_event(event);
    }

    /// Whether the `restored-content` option "versus-solo" is on: the single free game then also
    /// lists the shipped versus maps, which the original offers only in a network lobby
    /// (RESTORE-02-33).
    fn versus_solo(&self) -> bool {
        let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        let settings = &self.settings;
        set.option_value("restored-content", "versus-solo", &|id, key| {
            let value = settings.int("Mods", &format!("{id}.{key}"), i32::MIN);
            (value != i32::MIN).then_some(value)
        })
        .is_some_and(|v| v != 0)
    }

    /// The versus maps of `map\lan` a lobby offers (MP-01-19): every `map\lanfreegame` map
    /// seats three at most, and the four-seat versus maps (Circle_Of_Fate, The_Green_Sea,
    /// The_Pit, Winterlight_Peak, and since O5-45 / MAP-01-15 the version-4 SotP maps Desert_Cross,
    /// Frozen_Wastes, Tearwater_Valley, The_White_Kingdom - `mp.seats2v2`) are the 2v2 ones; the
    /// other SotP / TBoW maps seat 2 or 3. A stem both folders hold
    /// stays the free game's. Their folder is remembered for the start and the map hash.
    ///
    /// The active mods' own versus maps (`map\lan`, a folder or a packed mod) are their own group
    /// at the **top** of the list, in load order, exactly like the free game's mod group: a later
    /// map of the same stem replaces an earlier one, the install's map of that stem gives way, and
    /// the title carries the mod's id. Without this a mod's versus map was on no list at all
    /// (DOC-06): the LAN list read only the install's and the corpus's folder.
    fn lan_map_entries(&mut self) -> Vec<MapEntry> {
        let Some(boot) = self.boot.as_ref() else {
            return Vec::new();
        };
        let mut roots = vec![self.options.install.clone()];
        roots.extend(self.options.corpus.clone());
        // A mod's versus maps need no install folder, so the folder is optional.
        let lan = sf_mod::MapSources::new(&roots).folder_of("map/lan");
        let tables = boot
            .catalogs
            .database
            .as_deref()
            .map(sf_game::campaign::CampaignTables::from_database)
            .unwrap_or_default();
        let set = sf_mod::ModSet::resolve(&sf_mod::mods_root(&self.options.install));
        let mut out: Vec<MapEntry> = Vec::new();
        for (id, mod_dir) in mod_map_sources(&set, "lan") {
            for mut entry in read_entries(&mod_dir, boot.catalogs.database.as_deref(), &tables) {
                if entry.seats.is_empty()
                    || self
                        .free_maps
                        .iter()
                        .any(|m| m.stem.eq_ignore_ascii_case(&entry.stem))
                {
                    continue;
                }
                entry.title = format!("{id}: {}", entry.title);
                out.retain(|m| !m.stem.eq_ignore_ascii_case(&entry.stem));
                self.free_map_dirs
                    .insert(entry.stem.clone(), mod_dir.clone());
                out.push(entry);
            }
        }
        let Some(lan) = lan else {
            return out;
        };
        for entry in read_entries(&lan, boot.catalogs.database.as_deref(), &tables) {
            if entry.seats.is_empty()
                || self
                    .free_maps
                    .iter()
                    .any(|m| m.stem.eq_ignore_ascii_case(&entry.stem))
                || out.iter().any(|m| m.stem.eq_ignore_ascii_case(&entry.stem))
            {
                continue;
            }
            self.free_map_dirs.insert(entry.stem.clone(), lan.clone());
            out.push(entry);
        }
        out
    }

    /// The network mode changed (MP-01-19): a lobby's list adds the versus maps, the single
    /// game's drops them. A scenario driving the controls has its `mp_map` chosen here.
    pub(super) fn free_game_network(&mut self, mode: sf_ui::freegame::NetMode) {
        let multiplayer = mode != sf_ui::freegame::NetMode::Single;
        let versus = multiplayer || self.versus_solo();
        let need = versus
            && self
                .free_ui
                .as_ref()
                .is_some_and(|ui| ui.lan_maps.is_none());
        let fresh = need.then(|| self.lan_map_entries());
        let base = self.free_maps.clone();
        let want = self.options.mp.map.clone();
        let Some(ui) = self.free_ui.as_mut() else {
            return;
        };
        if let Some(maps) = fresh {
            ui.lan_maps = Some(maps);
        }
        let mut list = base;
        if versus {
            let maps = ui.lan_maps.clone().unwrap_or_default();
            list.extend(if multiplayer { maps } else { solo_versus(maps) });
        }
        ui.panel.set_maps(list);
        if let (true, Some(stem)) = (multiplayer && self.options.mp.controls, want) {
            ui.panel.select_stem(&stem);
        }
        self.note(format!("free game: network {mode:?}"));
    }

    /// The free-game screen's widget tree (a scenario's `click button <action>` finds them).
    pub(crate) fn free_game_tree(
        &self,
    ) -> Option<&sf_ui::tree::Tree<sf_ui::freegame::FreeGameAction>> {
        self.free_ui.as_ref().map(|ui| ui.panel.tree())
    }

    /// A typed character into the screen's focused text field.
    pub(super) fn free_game_text(&mut self, c: char) {
        if let Some(ui) = self.free_ui.as_mut() {
            ui.panel.text(c);
        }
    }

    /// A key on the free-game screen: Up/Down pick a map, Enter goes on, Escape goes back.
    /// While a text field has the focus, Backspace, Enter, Escape and Ctrl+V edit it.
    pub(super) fn free_game_key(&mut self, key: LiveKey) {
        let mut event = None;
        let focused = self
            .free_ui
            .as_ref()
            .is_some_and(|ui| ui.panel.focus().is_some());
        if focused {
            match key {
                LiveKey::V if self.ctrl_down => {
                    self.lobby_paste();
                    return;
                }
                LiveKey::Backspace => {
                    if let Some(ui) = self.free_ui.as_mut() {
                        ui.panel.backspace();
                    }
                    return;
                }
                LiveKey::Enter | LiveKey::Escape => {}
                _ => return,
            }
        }
        if let Some(ui) = self.free_ui.as_mut() {
            match key {
                LiveKey::Up => ui.panel.step_selection(-1),
                LiveKey::Down => ui.panel.step_selection(1),
                LiveKey::PageUp => ui
                    .panel
                    .step_selection(-(sf_ui::freegame::LIST_ROWS as i32)),
                LiveKey::PageDown => ui.panel.step_selection(sf_ui::freegame::LIST_ROWS as i32),
                LiveKey::Enter => event = ui.panel.enter(),
                LiveKey::Escape => event = ui.panel.escape(),
                _ => return,
            }
        }
        self.free_game_outcome_event(event);
    }

    pub(super) fn free_game_wheel(&mut self, notches: f32) {
        if let Some(ui) = self.free_ui.as_mut() {
            // Positive is away from the user: the list scrolls up.
            ui.panel.wheel(-(notches.round() as i32) * 3);
        }
    }

    fn free_game_outcome_event(&mut self, event: Option<FreeGameEvent>) {
        if let Some(e) = &event {
            if self.lobby_event(e) {
                return;
            }
        }
        match event {
            Some(FreeGameEvent::Back) => {
                // The green back arrow goes **one page back**, as the escape key does
                // (`FreeGamePanel::escape`): the stage page returns to the map list, and only
                // the setup page leaves to the menu. The playtest's R4: the arrow left the
                // game from the stage page, while "Cancel Game" returned to the list.
                if let Some(ui) = self.free_ui.as_mut() {
                    if nav_back(ui.panel.is_stage()) == NavBack::ToSetup {
                        let left = ui.panel.act(sf_ui::freegame::FreeGameAction::Cancel);
                        if let Some(left) = left {
                            self.lobby_event(&left);
                        }
                        return;
                    }
                }
                self.note("free game: back to the menu");
                self.lobby = None;
                self.free_ui = None;
                if let Err(e) = self.open_menu() {
                    self.note(format!("cannot reopen the menu: {e}"));
                    self.exit = true;
                }
            }
            Some(FreeGameEvent::Start(setup)) => {
                // The lobby's Start waits for its peers (MP-01-19); the session itself is
                // P7's (`play/mp.rs`).
                if let Some(lobby) = self.lobby.as_ref() {
                    match (&lobby.waiting, lobby.role) {
                        (Some(waiting), _) => self.note(waiting.clone()),
                        // The host's Start sends `Start` and starts the session (MP-01-20b).
                        (None, super::lobby::Role::Host) => self.lobby_start(),
                        (None, super::lobby::Role::Join) => {
                            self.note("LAN: the host starts the game")
                        }
                    }
                    return;
                }
                self.start_free_game(setup)
            }
            Some(FreeGameEvent::CreateHero) => {
                // The setup page's Change avatar (`0x1975` "New Character"): the creation
                // screen over the free game, whose Start comes back to this screen
                // (UI-01-66, UI-01-327).
                self.note("free game: create a character");
                if let Err(e) = self.open_creator() {
                    self.note(format!("cannot open character creation: {e}"));
                }
            }
            // The lobby's own events were taken above (`lobby_event`).
            Some(_) | None => {}
        }
    }

    /// The coop spawn's skill level: the lobby's difficulty index as the host sends it (UI-01-66:
    /// 0 less, 1 normal, 2 more; our Extreme counts as more), which is the order of the spawn
    /// system's `SkillLevel` (0 easy, 1 normal, 2 hard). Normal without a lobby.
    pub(super) fn coop_skill(&self) -> u8 {
        self.free_start
            .as_ref()
            .map_or(1, |s| s.setup.difficulty.min(2))
    }

    /// Start a fresh free game's creep camps (FREEGAME-01-02): the engine's coop spawn
    /// (0x008CEC50) for one human player at the session's skill (`+0x89`), on the map's camps
    /// and its chunk-`0x3B` factors. The coop spawn system of the
    /// platform's Lua state (`GdsRtsCoopSpawnSystem.lua`) builds each camp's machine: its first
    /// units, then waves on the global timer while the camp's buildings stand.
    pub(super) fn start_coop_spawns(
        &self,
        api: &mut sf_scriptapi::ScriptApi,
        map: &std::path::Path,
        skill: u8,
    ) {
        let doc = match sf_map::MapDocument::load(map) {
            Ok(doc) => doc,
            Err(e) => {
                self.note(format!("coop spawn: the map is not read: {e}"));
                return;
            }
        };
        let camps = coop_camps(&doc);
        let src = coop_spawn_script(&camps, coop_spawn_factors(&doc, 1), skill, 1);
        if src.is_empty() {
            return;
        }
        match api.eval(&src) {
            Ok(_) => self.note(format!(
                "coop spawn: {} creep camp(s) at skill {skill}",
                camps.len().min(26)
            )),
            Err(e) => self.note(format!("coop spawn: {e}")),
        }
    }

    /// A character save picked on the free game's pre-load list (FREEGAME-01-03; the engine's
    /// start code 7, "load the last character", PLAY-01-03): its hero is the hero step's outcome,
    /// so the lobby opens next, as after the creation screen.
    pub(super) fn free_game_character_chosen(&mut self) {
        if let Err(e) = self.open_free_game() {
            self.note(format!("cannot open the free-game screen: {e}"));
        }
    }

    /// Start the chosen game: the map, the hero template, one computer player per seat set so.
    pub(super) fn start_free_game(&mut self, setup: FreeGameSetup) {
        self.start_free_game_with(setup, None);
    }

    /// Start a free game from the command line (`--freegame STEM`, EDT-04's "try on a skirmish
    /// map"): the free-game screen is opened on the map, the ready-made avatar is taken and Start
    /// is pressed, so the window is in the game without a menu click. The map must be one the
    /// free game lists (the install's `map/lanfreegame` or the active mods' - a mod's own map is
    /// listed under its id, RACE-NEW/FREEGAME). Returns what could not be done.
    pub(crate) fn start_try_free_game(&mut self, stem: &str) -> Result<(), String> {
        if self.boot.is_none() {
            return Err("--freegame: the game data did not boot".to_string());
        }
        self.game_type = GameType::FreeGame;
        self.tutorial = false;
        self.imported = false;
        self.sotp_template = None;
        self.free_start = None;
        self.free_ui = None;
        self.avatar = Some(AvatarChoice::engine_start());
        if let Err(e) = self.open_free_game() {
            return Err(format!("--freegame: {e}"));
        }
        let Some(ui) = self.free_ui.as_mut() else {
            return Err("--freegame: the free-game screen did not open".to_string());
        };
        if !ui.panel.select_stem(stem) {
            return Err(format!(
                "--freegame: '{stem}' is not in the free-game list (the install's \
                 map/lanfreegame, or an active mod's)"
            ));
        }
        // The first ready-made avatar (the free game's predefined hero), as the playtest uses
        // it; the map's own seats stay as the lobby offers them.
        ui.panel.choose_first_ready_made();
        let event = ui.panel.act(sf_ui::FreeGameAction::Start);
        let Some(event @ FreeGameEvent::Start(_)) = event else {
            return Err(format!(
                "--freegame: the free-game screen refused the start of '{stem}'"
            ));
        };
        self.free_game_outcome_event(Some(event));
        Ok(())
    }

    /// Start a free game, a multiplayer one when `mp` holds the lobby's data (MP-01-20b).
    pub(super) fn start_free_game_with(&mut self, setup: FreeGameSetup, mp: Option<MpStart>) {
        let entry = self
            .free_maps
            .iter()
            .chain(
                self.free_ui
                    .as_ref()
                    .and_then(|ui| ui.lan_maps.as_ref())
                    .into_iter()
                    .flatten(),
            )
            .find(|m| m.stem == setup.map_stem)
            .cloned();
        // A lobby's seats are the section of the map for its team limit (MAP-01-15); the single
        // game uses the map's own list.
        let seats = match (&mp, entry.as_ref()) {
            (Some(mp), Some(m)) => m
                .seats_for(mp.team_limit)
                .unwrap_or_else(|| m.seats.clone()),
            (None, Some(m)) => m.seats.clone(),
            _ => Vec::new(),
        };
        // Each seat plays the race the stage chose for it (FACTION-02-4): its computer player,
        // its workers and the monument the load re-kinds.
        let mut seats = seats;
        let mut chosen = vec![None; seats.len()];
        for ((seat, race), slot) in seats.iter_mut().zip(&setup.races).zip(chosen.iter_mut()) {
            if *race != 0 && *race != seat.race {
                seat.race = *race;
                *slot = Some(*race);
            }
        }
        let versus = mp.is_none()
            && !self.free_maps.iter().any(|m| m.stem == setup.map_stem)
            && self
                .free_ui
                .as_ref()
                .and_then(|ui| ui.lan_maps.as_ref())
                .is_some_and(|maps| maps.iter().any(|m| m.stem == setup.map_stem));
        let start = FreeStart {
            setup,
            seats,
            mp,
            versus,
            chosen,
        };
        let Some(dir) = self.free_dir.clone() else {
            self.note("free game: no map folder");
            return;
        };
        self.note(format!(
            "free game: {} (hero {}, difficulty {}, {} computer player(s), human seat race {})",
            start.setup.map_stem,
            start.setup.template,
            start.setup.difficulty,
            start.computers().len(),
            start.human_seat().map_or(0, |seat| seat.race)
        ));
        self.game_type = GameType::FreeGame;
        self.tutorial = false;
        // A ready-made hero picked for the free game replaces the import: the character save
        // stays out of the start (PLAY-01-03/-07; FREEGAME-01-03, FREEGAME-01-12).
        if !start.setup.template.is_empty() {
            self.imported = false;
            self.import_carry = None;
        }
        self.sotp_template = None;
        self.options.load = None;
        let map_dir = self
            .free_map_dirs
            .get(&start.setup.map_stem)
            .unwrap_or(&dir);
        self.options.map = Some(map_dir.join(format!("{}.map", start.setup.map_stem)));
        self.options.hero_at = start
            .human_seat()
            .map(|s| sf_game::Cell::new(s.cell.0, s.cell.1));
        self.free_outcome = None;
        self.free_armed = false;
        self.free_teams_out = 0;
        self.free_fell.clear();
        self.free_fell_started = false;
        self.free_start = Some(start);
        self.free_ui = None;
        self.start_loading();
    }

    /// The computer players of a free game start: each one an avatar of its own on its seat's
    /// cell with the starter plan board. They are played by `sf-ai` (AI-02, H14; the loader
    /// adds them to the game with [`computer_seats`]); the world keeps each one's record
    /// (race, seat) in its AI player table in the conventional mode, so a save carries it and
    /// the old economy of AI-01-27 does not run. Called by the loader on the fresh world.
    pub(super) fn add_free_game_players(&self, world: &mut sf_game::World, boot: &Boot) {
        let Some(start) = self.free_start.as_ref() else {
            return;
        };
        // A lobby's game is a free game on any map, a versus map with a platform row too
        // (MP-01-20b).
        if start.mp.is_some() || start.versus {
            world.set_multiplayer_free_game();
        }
        for (owner, seat) in start.computers() {
            let cell = sf_game::Cell::new(seat.cell.0, seat.cell.1);
            // The seat's cell is its start point, which is its bindstone's own anchor: a figure
            // put there stands in no walk sector and can never move (r67). Every avatar
            // placement of the engine goes through the free-place ring search with the range
            // {0, 10} (0x0074E9A0 from 0x006BA730, CAMPAIGN-01-14), as the human's start does
            // (`choose_hero`).
            let at = world
                .free_standing_near(cell, 0, world.rules.bind_search_radius)
                .unwrap_or(cell);
            // A computer seat starts as a multiplayer player does: a multiplayer hero template
            // (`predefined\pdm_*`) with its own six-race plan board and rune board. The
            // campaign kit `SK_ALL` holds human plans only (PLAY-01-07), so a dark-race or orc
            // seat on it had no plan to build or to train from (r66 regression, AI-02-13).
            // Built as the player's predefined avatar is (`template_avatar`): the template's
            // sheet, head, sex and worn kit under its shown name; the figure's own head word and
            // FEMALE flag are what the renderer dresses it with (FIG-STAT-T4, r68).
            let template = computer_template(boot, owner);
            if let Some(units) = world.units.clone() {
                let mut avatar = match template.as_ref() {
                    Some((t, name)) => {
                        let mut choice = t.choice.clone();
                        choice.name = name.clone();
                        units.build_avatar(&choice, &t.kit, at)
                    }
                    None => units.build_avatar(
                        &AvatarChoice::default(),
                        &sf_game::StarterKit::default(),
                        at,
                    ),
                };
                avatar.owner = owner;
                avatar.cell = at;
                avatar.destination = at;
                if let Some(slot) = world.free_slot() {
                    world.insert(slot, avatar);
                    world.start_idle(slot);
                }
            }
            match template.map(|(t, _)| t) {
                Some(t) if !t.plans.is_empty() => {
                    world.apply_plan_kit(owner, &t.plans);
                    world.start_rune_board(owner, &t.kit.runeboard);
                }
                _ => {
                    if let Some(kit) = boot.catalogs.plan_kit.as_ref() {
                        world.apply_plan_kit(owner, kit);
                    }
                }
            }
            // A mod faction has no predefined template row (FACTION-01): give its seat the
            // faction's own complete building and unit board on its engine race's shelf, as the
            // human's records do (`give_human_records`), so the AI seat can build and train.
            world.give_faction_plans(owner);
            let race = if seat.race != 0 {
                seat.race
            } else {
                sf_ai::home_race(world, cell).unwrap_or(1)
            };
            world.add_computer_seat(owner, race, cell, start.level_of(owner));
            // Every seat's player is bound to its own start point, as the human's is and as the
            // engine's `StartGame` fills each player's hero block from the start point it was
            // given (0x00599040, AI-02/F3-6): a death with no claimed stone returns the seat's
            // avatar to its own start, never to another seat's. The original's computer player has
            // no avatar and sends no placement, so no bindstone is handed to the seat here.
            let point = sf_game::BindPoint::at(world.map_number(), cell);
            world.activate_bind_point_for(owner, point);
        }
        // A single game on a versus map: the seats' teams become the players' clans (MAP-01-15).
        for (owner, clan) in start.solo_clans() {
            world.set_clan(owner, clan);
        }
        self.add_other_humans(world, boot);
    }

    /// A multiplayer game's other human players (MP-01-20b): each owner's avatar from its own
    /// lobby hero card - the character save the card carries (an imported hero, NET-04), else the
    /// predefined template it names, else the created hero's choice - on its seat, with the
    /// per-owner state the loader gives owner 1 (progress, worn set, statistics, bind point, plan
    /// board, rune board, purse). Every peer builds the same; the spells come after the world is
    /// armed ([`Shell::teach_other_humans`]). Then the lobby's teams (MP-02-01).
    fn add_other_humans(&self, world: &mut sf_game::World, boot: &Boot) {
        let Some(start) = self.free_start.as_ref() else {
            return;
        };
        let Some(mp) = start.mp.as_ref() else {
            return;
        };
        // An imported hero brings its rune board, which needs the hero tables.
        world.heroes.catalog = boot.catalogs.heroes.clone();
        for (owner, seat) in start.other_humans() {
            let Some(card) = mp.heroes.get(&owner) else {
                continue;
            };
            let cell = sf_game::Cell::new(seat.cell.0, seat.cell.1);
            let at = world
                .free_standing_near(cell, 0, world.rules.bind_search_radius)
                .unwrap_or(cell);
            // An imported hero is built from the character save its card carries, exactly as a
            // solo import is built (NET-04): the save's choice, sheet, level, worn set, purse,
            // bag and spell bar - not the card's summary.
            let imported = card_import(card);
            let named = mp_template(boot, card);
            let template = named.as_ref().map(|(hero, _)| *hero);
            let choice = imported.as_ref().map_or_else(
                || super::lobby::choice_of_card(card),
                |carry| carry.choice.clone(),
            );
            let figure = match named.as_ref() {
                Some((hero, name)) => boot.catalogs.template_avatar(hero, name, at),
                None => boot.catalogs.new_avatar(&choice, at),
            };
            let Some(mut avatar) = figure else {
                continue;
            };
            avatar.owner = owner;
            avatar.cell = at;
            avatar.destination = at;
            let Some(slot) = world.free_slot() else {
                continue;
            };
            world.insert(slot, avatar);
            world.start_idle(slot);
            if let Some(carry) = imported.as_ref() {
                crate::saves::apply_import(world, slot, boot.catalogs.units.as_deref(), carry);
            }
            give_human_records(
                world,
                boot,
                owner,
                slot,
                template,
                cell,
                imported.as_ref().map(|carry| carry.progress),
            );
        }
        for (owner, clan) in &mp.clans {
            world.set_clan(*owner, *clan);
        }
        // Every human's fog seat, on every peer: the window's minimap otherwise adds only its
        // own hero's seat to the world's fog on its first step (`ingame::minimap` `ensure_seat`),
        // and the two peers' `Visibility` parts differed from tick 8 on (the headless
        // reproduction of the `mp_play` stall at the first hash tick, MP-01-20b).
        let side = world.grid.size();
        if side != 0 {
            world.visibility.enable(&mp.humans(), side);
        }
    }

    /// The other human players' ability slots and spells (MP-01-20b), after the world is armed,
    /// as the loader teaches owner 1's hero.
    pub(super) fn teach_other_humans(&self, world: &mut sf_game::World, boot: &Boot) {
        let Some(start) = self.free_start.as_ref() else {
            return;
        };
        let Some(mp) = start.mp.as_ref() else {
            return;
        };
        for (owner, _) in start.other_humans() {
            let Some(card) = mp.heroes.get(&owner) else {
                continue;
            };
            let Some(slot) = world.avatar_of(owner) else {
                continue;
            };
            let template = mp_template(boot, card).map(|(hero, _)| hero);
            let choice = super::lobby::choice_of_card(card);
            let imported = card_import(card);
            let abilities = super::loading::hero_abilities(
                None,
                Some(&choice),
                template,
                imported.as_ref().map(|carry| carry.abilities.as_slice()),
            );
            if world.xp.abilities(owner).is_none() {
                world.xp.set_abilities(owner, abilities.clone());
            }
            boot.catalogs.teach_hero(
                world,
                slot,
                &abilities,
                false,
                template.map(|hero| &hero.kit),
            );
            // The start's sheet sync (SPELL-01-52): the other human's level-1 arts as well
            // (their own ability slots, which `hero_abilities` just gave them).
            world.start_sheet_sync(owner);
        }
    }

    /// The engine's difficulty byte of the free game being started (0 without one; the campaign
    /// stays 0, RACE-01-18).
    pub(super) fn free_engine_difficulty(&self) -> u8 {
        self.free_start
            .as_ref()
            .map_or(0, FreeStart::engine_difficulty)
    }
}

/// The per-owner state of one other human player at its start (MP-01-20b): progress, worn set,
/// statistics, bind point at `cell`, plan board, rune board and purse - what the loader gives
/// owner 1, and what a checkpoint of the retail save format cannot carry for any other owner
/// (it holds one player database, `sf-gamesave`), so a resume rebuilds it the same way
/// ([`Shell::restore_human_records`], MP-01-21).
///
/// `progress` is the character save's record when the player's card carried one (an imported
/// hero, NET-04): its level, experience and free points, not a fresh level-1 record with the
/// avatar's level and no experience.
fn give_human_records(
    world: &mut sf_game::World,
    boot: &Boot,
    owner: u16,
    slot: u16,
    template: Option<&crate::play::TemplateHero>,
    cell: sf_game::Cell,
    progress: Option<sf_game::experience::HeroProgress>,
) {
    let level = world.figure(slot).map_or(1, |f| f.level.max(1));
    world.xp.set_hero(
        owner,
        progress.unwrap_or(sf_game::experience::HeroProgress {
            level,
            ..Default::default()
        }),
    );
    if let Some(worn) = world.figure(slot).map(|f| f.equipment) {
        world.heroes.equipment.insert((owner, 0), worn);
    }
    world.start_player_stats(owner);
    if world.bind_points_of(owner).is_empty() {
        world.bind_at_start(owner, cell);
    }
    // An imported hero brought its own plan board with its item list (FREEGAME-01-04).
    if progress.is_none() {
        let seat_template = boot.catalogs.predefined.get(FREE_GAME_TEMPLATE);
        if let Some(kit) = free_game_plans(template, seat_template) {
            world.apply_plan_kit(owner, kit);
        }
    }
    world.give_faction_plans(owner);
    if let Some(hero) = template {
        world.heroes.catalog = boot.catalogs.heroes.clone();
        world.start_rune_board(owner, &hero.kit.runeboard);
        if hero.wallet_copper != 0 {
            world.loot.set_copper(owner, hero.wallet_copper);
        }
    }
}

impl Shell {
    /// After a checkpoint of a multiplayer game was loaded (MP-01-21): the other human players'
    /// own records, which the retail save cannot hold for any owner but the first, are given
    /// again from their hero cards - only to an owner whose avatar the save has and whose
    /// progress record it lacks. Their hero progress, purse and inventory therefore start from
    /// the card again after a resume (a documented deviation, MP-01-21); owner 1's own are the
    /// save's. Called by the loader on the loaded world, the same on every peer.
    pub(super) fn restore_human_records(&self, world: &mut sf_game::World, boot: &Boot) {
        // The import checks every item and rune against the tables, which a loaded world gets
        // only later in the build.
        if world.loot.catalog.is_none() {
            world.loot.catalog = boot.catalogs.loot.clone();
        }
        world.heroes.catalog = boot.catalogs.heroes.clone();
        for (owner, card) in &self.mp_cards {
            if *owner <= 1 || world.xp.hero(*owner).is_some() {
                continue;
            }
            let Some(slot) = world.avatar_of(*owner) else {
                continue;
            };
            let cell = world.figure(slot).map(|f| f.cell).unwrap_or_default();
            let named = mp_template(boot, card);
            let template = named.as_ref().map(|(hero, _)| *hero);
            // The card's character save again, when it is an imported hero (NET-04): the retail
            // save holds owner 1's records only, so this owner's sheet, purse, bag and bar come
            // from the file the card carries - not from the card's summary.
            let imported = card_import(card);
            if let Some(carry) = imported.as_ref() {
                crate::saves::apply_import(world, slot, boot.catalogs.units.as_deref(), carry);
            }
            give_human_records(
                world,
                boot,
                *owner,
                slot,
                template,
                cell,
                imported.as_ref().map(|carry| carry.progress),
            );
        }
    }

    /// The other humans' ability slots and spells after a checkpoint's load, once the world is
    /// armed (as [`Shell::teach_other_humans`] does after a fresh start): for every human but
    /// owner 1 whose card is known, in owner order, the same on every peer.
    pub(super) fn teach_restored_humans(&self, world: &mut sf_game::World, boot: &Boot) {
        for (owner, card) in &self.mp_cards {
            if *owner <= 1 {
                continue;
            }
            let Some(slot) = world.avatar_of(*owner) else {
                continue;
            };
            let template = mp_template(boot, card).map(|(hero, _)| hero);
            let choice = super::lobby::choice_of_card(card);
            let imported = card_import(card);
            let abilities = super::loading::hero_abilities(
                None,
                Some(&choice),
                template,
                imported.as_ref().map(|carry| carry.abilities.as_slice()),
            );
            if world.xp.abilities(*owner).is_none() {
                world.xp.set_abilities(*owner, abilities.clone());
            }
            boot.catalogs.teach_hero(
                world,
                slot,
                &abilities,
                false,
                template.map(|hero| &hero.kit),
            );
            // The start's sheet sync (SPELL-01-52): their level-1 arts as well.
            world.start_sheet_sync(*owner);
        }
    }
}

/// The predefined template a multiplayer player's hero card names, under the name the single
/// game gives it (`free_hero_name`); `None` for a created hero (MP-01-20b).
pub(super) fn mp_template<'a>(
    boot: &'a Boot,
    card: &sf_net::hero::HeroCard,
) -> Option<(&'a TemplateHero, String)> {
    let stem = card.template.as_str();
    if stem.is_empty() {
        return None;
    }
    let hero = boot.catalogs.predefined.get(stem)?;
    let name = free_hero_name(boot.catalogs.database.as_deref(), stem, &hero.choice.name);
    Some((hero, name))
}

/// The character save a multiplayer hero card carries, when the card is an imported hero
/// (NET-04, FREEGAME-01-03): the blob is the original's own character file, read exactly as a
/// solo import reads it ([`crate::saves::import_from_bytes`]), so a peer builds the same hero the
/// sender plays. `None` for a card without a save, one whose bytes are not a character save, and
/// a ready-made template - a picked template replaces the import, as it does in a solo start
/// (`Shell::start_free_game_with`).
pub(super) fn card_import(card: &sf_net::hero::HeroCard) -> Option<crate::saves::ImportedAvatar> {
    if !card.template.is_empty() || card.save.is_empty() {
        return None;
    }
    crate::saves::import_from_bytes(&card.save, Path::new("<lobby hero card>"))
}

/// The multiplayer hero a computer seat starts from, as its stem: the lobby's own list of
/// avatars (`pdm_01..10`, or the `p` variants with the Phoenix features - the list the player
/// picks from, [`free_game_templates`]) in order, one per owner (ours: the original's player
/// picks his; the draw only has to be fixed so a replay, a save and the names agree). Before
/// r68 every `pdm_*` key took part, so the second seat drew `pdm_01p`, the first seat's hero
/// again.
fn computer_template_stem(
    predefined: &std::collections::BTreeMap<String, TemplateHero>,
    phoenix: bool,
    owner: u16,
) -> Option<String> {
    let stems: Vec<String> = free_game_templates(predefined.keys().map(String::as_str), phoenix)
        .into_iter()
        .filter(|stem| predefined.get(stem).is_some_and(|h| !h.plans.is_empty()))
        .collect();
    if stems.is_empty() {
        return None;
    }
    stems
        .get(usize::from(owner.saturating_sub(FIRST_AI_OWNER)) % stems.len())
        .cloned()
}

/// The computer seat `owner`'s hero template and its shown name (the template's, in the install
/// language: [`free_hero_name`]).
pub(super) fn computer_template(boot: &Boot, owner: u16) -> Option<(&TemplateHero, String)> {
    let predefined = &boot.catalogs.predefined;
    let stem = computer_template_stem(predefined, boot.addons.addon2, owner)?;
    let hero = predefined.get(&stem)?;
    let name = free_hero_name(boot.catalogs.database.as_deref(), &stem, &hero.choice.name);
    Some((hero, name))
}

/// Where the free-game screen's nav back arrow leads (R4): one page back - the stage page to the
/// map list, the setup page to the menu. `FreeGamePanel::escape` already goes one page back; the
/// arrow's event (`FreeGameAction::Back`, the nav's `btBack_Main`) is routed the same way here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum NavBack {
    /// The panel's stage page: back to the setup page (the map list).
    ToSetup,
    /// The panel's setup page: back to the main menu.
    ToMenu,
}

fn nav_back(stage: bool) -> NavBack {
    if stage {
        NavBack::ToSetup
    } else {
        NavBack::ToMenu
    }
}

/// A free game's plan board (R7): the lobby avatar's own `[Plans]` when it has one, else the board
/// every free-game seat gets (the free-game template's). A created hero plays the seat's board
/// too: a free game has no campaign kit (PLAY-01-07), so without this the Build window never opens
/// on it. An imported hero is not asked here: it plays the plans of its own character save
/// (FREEGAME-01-04, 0x00628A20).
pub(super) fn free_game_plans<'a>(
    chosen: Option<&'a TemplateHero>,
    seat: Option<&'a TemplateHero>,
) -> Option<&'a sf_game::rts::PlanKit> {
    chosen
        .map(|hero| &hero.plans)
        .filter(|plans| !plans.is_empty())
        .or_else(|| {
            seat.map(|hero| &hero.plans)
                .filter(|plans| !plans.is_empty())
        })
}

/// The free game's computer players' avatars by figure slot, each under its player's name. The
/// engine names an avatar (figure kind 10) after its player (0x006FDECB -> the player record's
/// name, 0x006A2770); a computer seat's player is ours (AI-02), named after the hero it plays.
/// Derived from the seat's owner, so a loaded game names them as the fresh one did.
pub(super) fn computer_avatar_names(
    world: &sf_game::World,
    boot: &Boot,
) -> std::collections::BTreeMap<u16, String> {
    if !world.is_free_game() {
        return std::collections::BTreeMap::new();
    }
    world
        .computer_seats()
        .keys()
        .filter_map(|&owner| {
            let slot = world.avatar_of(owner)?;
            let (_, name) = computer_template(boot, owner)?;
            Some((slot, name))
        })
        .collect()
}

/// The computer players a free-game world records (its computer seats, AI-02: the fresh game's,
/// or a loaded save's, each with its own level) as `sf-ai` seats.
pub(super) fn computer_seats(world: &sf_game::World) -> Vec<sf_ai::SeatSetup> {
    if !world.is_free_game() {
        return Vec::new();
    }
    world
        .computer_seats()
        .iter()
        .map(|(&owner, s)| sf_ai::SeatSetup {
            owner,
            race: if s.race != 0 {
                s.race
            } else {
                sf_ai::home_race(world, s.home).unwrap_or(1)
            },
            home: s.home,
            difficulty: sf_ai::Difficulty::from_level(s.level),
            control_avatar: true,
        })
        .collect()
}

impl Shell {
    /// After a frame or a tick of a free game: is the local player out, or has he won? Shows the
    /// engine's string (`0x1B94` "You have won", `0x1B92` "You have been defeated") once and
    /// latches the outcome - nothing else happens (FREEGAME-01-07).
    ///
    /// `0x005862B0` sets its flag (`+0x150` / `+0x154`) and queues the message through
    /// `0x0057FCD0`; the session keeps running (no game code reads the flag again), so the dead
    /// avatar still follows the player-death rule - the 200-tick `0x1F94` heartbeat or the
    /// screen's click brings it back at its bind point (`0x00628630` -> `0x00630340`), which in a
    /// free game is the seat's own start (FREEGAME-01-05). The statistics panel is the **session
    /// end**'s screen (`0x00583660`'s free-game branch -> `0x00599B80`, UI-01-97), i.e. it opens
    /// when the player leaves the game, never at the defeat itself.
    pub(super) fn check_free_outcome(&mut self) {
        if self.game_type != GameType::FreeGame {
            return;
        }
        let Some(game) = self.game.as_deref_mut() else {
            return;
        };
        // A multiplayer game judges this window's own owner (its seat, and its team through the
        // clan test of `free_game_outcome`; MP-01-20b, MP-02-04).
        let mp = game.mp().is_some();
        let me = game.mp().map_or(play::HERO_OWNER, |mp| mp.me());
        let outcome = match self.free_outcome {
            Some(_) => None,
            None => free_game_outcome(game.world_ref(), me, &mut self.free_armed),
        };
        let players = if mp {
            team_rows(game.world_ref(), me)
        } else {
            Vec::new()
        };
        // The single-player free game's check posts its one string (0x005862B0). A multiplayer
        // game's trigger (0x00593E30 / 0x00593C40) posts the local player's own line, each other
        // player's defeat on the pass it happens (0x1B93), a gone peer (0x1B90) and the teams'
        // lines (UIG-08).
        let mut notices: Vec<(sf_ui::EndKind, Option<u8>)> = Vec::new();
        if mp {
            // 0x1B90 "Player has left the game": a goodbye or the lost watch (MP-01-22).
            if let Some(session) = game.mp_mut() {
                for _ in session.take_parted() {
                    notices.push((sf_ui::EndKind::PlayerLeft, None));
                }
                // Who left is not told as defeated too once the map is without them: the engine
                // drops the leaver's row (0x00593E30). A lost peer may come back and keeps its own.
                self.free_fell.extend(session.goodbyes());
            }
            // 0x1B93 "A player has been defeated": the engine walks every player row on each pass
            // and posts for a row that has just become out (the row's own latch +0x1E). The first
            // pass seeds the latch without a line, as the engine's first pass only sets its table up.
            let computers = game.world_ref().computer_seats();
            for p in &players {
                if p.owner == me || computers.contains_key(&p.owner) {
                    continue;
                }
                if p.out && self.free_fell.insert(p.owner) && self.free_fell_started {
                    notices.push((sf_ui::endgame::other_player_defeated(), None));
                }
            }
            self.free_fell_started = true;
        }
        if let Some(outcome) = outcome {
            let kind = match outcome {
                FreeOutcome::Won => sf_ui::EndKind::Won,
                FreeOutcome::Lost => sf_ui::EndKind::Defeated,
            };
            if mp {
                notices.extend(
                    sf_ui::endgame::own_notices(me, &players)
                        .into_iter()
                        .map(|k| (k, None)),
                );
            } else {
                notices.push((kind, None));
            }
        }
        // The teams are looked at on every pass, whatever the local game has come to
        // (FREEGAME-01-11).
        notices.extend(
            sf_ui::endgame::team_notices(me, &players, &mut self.free_teams_out)
                .into_iter()
                .map(|(kind, team)| (kind, Some(team))),
        );
        let texts: Vec<String> = self.boot.as_ref().map_or_else(Vec::new, |b| {
            notices
                .iter()
                .map(|(kind, team)| sf_ui::endgame::notice_text(&b.strings, *kind, *team))
                .collect()
        });
        if let Some(game) = self.game.as_deref_mut() {
            for text in &texts {
                // The engine's message queue shows one line at a time (0x0057FCD0); a pass can
                // post a player's and a team's line together (UI-01-MSGQ).
                game.queue_notice(text);
            }
        }
        if let Some(outcome) = outcome {
            self.free_outcome = Some(outcome);
            self.note(format!("free game: {}", outcome.name()));
        }
    }

    /// How the running free game ended, when it has (for the probes and the tests).
    #[allow(dead_code)]
    pub(crate) fn free_outcome(&self) -> Option<FreeOutcome> {
        self.free_outcome
    }

    /// The free-game screen, for the probes and the tests.
    #[allow(dead_code)]
    pub(crate) fn free_game_panel(&self) -> Option<&FreeGamePanel> {
        self.free_ui.as_ref().map(|u| &u.panel)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod chosen_race_tests {
    use super::{race_choices, FreeStart};
    use sf_game::rts::substitute::ModMonument;
    use sf_ui::{FreeGameSetup, SeatInfo, SlotKind};

    const UNDEAD: ModMonument = ModMonument {
        race: 7,
        kind: 0x1000,
        label: None,
    };

    fn seat(race: u8) -> SeatInfo {
        SeatInfo {
            label: String::new(),
            race,
            cell: (0, 0),
            one_race: true,
            team: 0,
        }
    }

    /// FACTION-02-4: only a seat whose chosen race differs from its own re-kinds, a closed seat
    /// never, and a race maps to its monument kind (a shipped race's or the mod race's).
    #[test]
    fn a_start_re_kinds_only_the_seats_that_chose_another_race() {
        let start = FreeStart {
            setup: FreeGameSetup {
                map_stem: "Coop_02_dark".into(),
                slots: vec![SlotKind::Human, SlotKind::Computer, SlotKind::Closed],
                difficulty: 1,
                levels: Vec::new(),
                races: vec![7, 4, 7],
                template: String::new(),
            },
            seats: vec![seat(7), seat(4), seat(5)],
            mp: None,
            versus: false,
            chosen: vec![Some(7), None, Some(7)],
        };
        assert_eq!(
            start.chosen_kinds(&[UNDEAD]),
            vec![Some(0x1000), None, None]
        );
        let mut start = start;
        start.chosen = vec![Some(1), Some(7), None];
        assert_eq!(
            start.chosen_kinds(&[UNDEAD]),
            vec![Some(0x303), Some(0x1000), None]
        );
        // A mod race no longer enabled re-kinds nothing.
        assert_eq!(start.chosen_kinds(&[]), vec![Some(0x303), None, None]);
    }

    #[test]
    fn the_race_list_holds_the_six_races_then_the_mod_races() {
        let list = race_choices(None, &[UNDEAD]);
        let races: Vec<u8> = list.iter().map(|(r, _)| *r).collect();
        assert_eq!(races, vec![1, 2, 3, 4, 5, 6, 7]);
        // Without a database a mod race is named by its number.
        assert_eq!(list[6].1, "#7");
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod seat_race_tests {
    use super::{free_game_plans, read_entries, seat_race};
    use crate::play::TemplateHero;
    use std::path::{Path, PathBuf};

    /// A ChunkFile v2 image with one 2022 table (27-byte rows: CreoID @0, DayVisRange @1,
    /// StringID @7), the schema `GameData.cff` uses. DayVisRange is a real 20, so a byte field
    /// read as a word would return `CreoID + DayVisRange << 8` and this fixture would notice
    /// (`seat_race`).
    fn races_database(rows: &[(u16, u16)]) -> sf_data::Database {
        let mut payload = Vec::new();
        for &(race, string) in rows {
            let mut r = vec![0u8; 27];
            r[0..2].copy_from_slice(&race.to_le_bytes());
            r[1] = 20;
            r[7..9].copy_from_slice(&string.to_le_bytes());
            payload.extend_from_slice(&r);
        }
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&[0u8; 12]);
        out.extend_from_slice(&2022u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&payload);
        sf_data::Database::parse(&out).expect("the table parses")
    }

    #[test]
    fn a_label_names_an_engine_race_a_mod_race_or_falls_back_to_human() {
        // Races 7, 8 and 9 carry their own name texts (9007, 9008, 9009).
        let db = races_database(&[(7, 9007), (8, 9008), (9, 9009)]);
        // The engine's labels keep their races (1049 dwarf, 1051 orc), with or without a table.
        assert_eq!(seat_race(Some(&db), 1049), 2);
        assert_eq!(seat_race(None, 1051), 5);
        // A mod race's label maps through its race row.
        assert_eq!(seat_race(Some(&db), 9007), 7);
        assert_eq!(seat_race(Some(&db), 9008), 8);
        assert_eq!(seat_race(Some(&db), 9009), 9);
        // An unknown label, or no table, stays human as before.
        assert_eq!(seat_race(Some(&db), 4242), 1);
        assert_eq!(seat_race(None, 9007), 1);
    }

    /// The race names of the fixture: text ids 9007..=9009 are the race rows' `StringID`s and the
    /// start markers' labels.
    const FIXTURE_RACES: [(u16, &str); 3] = [(7, "Gnomes"), (8, "Ogres"), (9, "Wraiths")];

    fn corpus() -> Option<PathBuf> {
        let dir = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from)?;
        dir.join("map").join("lanfreegame").is_dir().then_some(dir)
    }

    /// Write a mod folder (`<out>/mods.json`, `<out>/mod/races789`) with a patched copy of the
    /// corpus's free-game map that has the most start markers (its first three markers carry the
    /// labels 9007..=9009), the race rows 7, 8 and 9 (2022) and their name texts (2016). Nothing
    /// of the install is committed: the copy lives under `out`, which is a build output.
    fn write_races_fixture(out: &Path, corpus: &Path) -> PathBuf {
        let maps = corpus.join("map").join("lanfreegame");
        let best = std::fs::read_dir(&maps)
            .unwrap()
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map")))
            .filter_map(|p| {
                let doc = sf_map::MapDocument::load(&p).ok()?;
                let n = doc
                    .views
                    .lightmap
                    .as_ref()?
                    .markers
                    .as_ref()?
                    .groups
                    .first()?
                    .len();
                Some((n, p))
            })
            .max_by_key(|(n, p)| (*n, std::cmp::Reverse(p.clone())))
            .map(|(_, p)| p)
            .expect("a free-game map with markers");
        let mut doc = sf_map::MapDocument::load(&best).unwrap();
        let markers: Vec<(u16, u16, u16)> = doc
            .views
            .lightmap
            .as_ref()
            .and_then(|l| l.markers.as_ref())
            .and_then(|m| m.groups.first())
            .map(|g| g.iter().map(|k| (k.x, k.y, k.label_id)).collect())
            .unwrap_or_default();
        // The label sits in the chunk's payload right after the marker's two cell words.
        let chunk = doc
            .chunks
            .iter_mut()
            .find(|c| c.base_id == 0x35)
            .expect("the lightmap chunk");
        for (i, (x, y, label)) in markers.iter().take(FIXTURE_RACES.len()).enumerate() {
            let mut needle = Vec::new();
            for w in [x, y, label] {
                needle.extend_from_slice(&w.to_le_bytes());
            }
            let at = chunk
                .payload
                .windows(6)
                .position(|w| w == needle.as_slice())
                .expect("the marker record is in the payload");
            let new = FIXTURE_RACES[i].0 + 9000;
            chunk.payload[at + 4..at + 6].copy_from_slice(&new.to_le_bytes());
        }
        let moddir = out.join("mod").join("races789");
        let mapdir = moddir.join("map").join("lanfreegame");
        let data = moddir.join("data");
        std::fs::create_dir_all(&mapdir).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        let stem = "Mod_Races_789";
        std::fs::write(mapdir.join(format!("{stem}.map")), doc.encode()).unwrap();
        std::fs::write(
            out.join("mods.json"),
            r#"{ "mods": [ { "id": "races789", "path": "mod/races789" } ] }"#,
        )
        .unwrap();
        std::fs::write(
            moddir.join("sfmod.json"),
            r#"{ "id": "races789", "name": "Three new races", "version": "1.0.0" }"#,
        )
        .unwrap();
        let races: Vec<serde_json::Value> = FIXTURE_RACES
            .iter()
            .map(|(race, _)| {
                serde_json::json!({ "key": race, "fields": {
                    "CreoID": race, "StringID": u32::from(*race) + 9000, "Faction": 13 } })
            })
            .collect();
        std::fs::write(
            data.join("2022.json"),
            serde_json::to_string_pretty(&serde_json::json!({ "rows": races })).unwrap(),
        )
        .unwrap();
        let texts: Vec<serde_json::Value> = FIXTURE_RACES
            .iter()
            .map(|(race, name)| {
                let id = u32::from(*race) + 9000;
                serde_json::json!({ "key": id, "fields": {
                    "TextID": id, "LanguageID": 1, "Content": name } })
            })
            .collect();
        std::fs::write(
            data.join("2016.json"),
            serde_json::to_string_pretty(&serde_json::json!({ "rows": texts })).unwrap(),
        )
        .unwrap();
        mapdir
    }

    #[test]
    fn a_packed_mods_free_game_map_is_listed_in_the_mod_group() {
        let Some(corpus) = corpus() else {
            println!("skip: no corpus");
            return;
        };
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: no install");
            return;
        };
        // The fixture mod as a folder first, then its map file packed as `packed.ofpak`.
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/freegame-r60");
        let loose = base.join(format!("loose_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&loose);
        let mapdir = write_races_fixture(&loose, &corpus);
        let bytes = std::fs::read(mapdir.join("Mod_Races_789.map")).unwrap();
        let root = base.join(format!("packed_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pack = sf_mod::package::build(
            "packed789",
            "1.0.0",
            None,
            vec![
                (
                    "sfmod.json".to_string(),
                    br#"{ "id": "packed789", "name": "Packed free-game map", "version": "1.0.0" }"#
                        .to_vec(),
                ),
                ("map/lanfreegame/Mod_Races_789.map".to_string(), bytes),
            ],
        )
        .unwrap();
        std::fs::write(root.join("packed789.ofpak"), pack).unwrap();
        std::fs::write(
            root.join("mods.json"),
            r#"{ "mods": [ { "id": "packed789", "path": "packed789.ofpak" } ] }"#,
        )
        .unwrap();
        let set = sf_mod::ModSet::resolve(&root);
        assert_eq!(
            set.package_paths().len(),
            1,
            "the pack is an active mod: {:?}",
            set.notes()
        );
        let sources = super::mod_map_sources(&set, "lanfreegame");
        assert_eq!(sources.len(), 1, "{sources:?}");
        assert_eq!(sources[0].0, "packed789");
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok();
        let tables = db
            .as_ref()
            .map(sf_game::campaign::CampaignTables::from_database)
            .unwrap_or_default();
        let entries = read_entries(&sources[0].1, db.as_ref(), &tables);
        assert_eq!(entries.len(), 1);
        // The pack's entry names are lower case once unpacked to the cache.
        assert!(entries[0].stem.eq_ignore_ascii_case("Mod_Races_789"));
        assert_eq!(entries[0].seats.len(), 3);
        let _ = std::fs::remove_dir_all(&loose);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// RESTORE-02-33: the single game's versus list leaves out exactly the shipped
    /// maps with a start whose label names no one race.
    #[test]
    fn the_solo_versus_list_leaves_out_the_maps_with_an_unnamed_race() {
        let (Some(corpus), Some(install)) = (
            corpus(),
            std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from),
        ) else {
            println!("skip: no corpus/install");
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok();
        let tables = db
            .as_ref()
            .map(sf_game::campaign::CampaignTables::from_database)
            .unwrap_or_default();
        let lan = sf_mod::MapSources::new(&[install, corpus])
            .folder_of("map/lan")
            .expect("map/lan");
        let mut all = read_entries(&lan, db.as_ref(), &tables);
        all.retain(|m| !m.seats.is_empty());
        assert_eq!(all.len(), 26);
        // The versus maps' info (UI-01-66, 0x009D98A0): Ankbrand is two teams of two players.
        assert!(all.iter().all(|m| m.versus_size.is_some()));
        let ankbrand = all
            .iter()
            .find(|m| m.stem.ends_with("-Ankbrand"))
            .expect("SotP-Ankbrand");
        assert_eq!(ankbrand.versus_size, Some((4, 2)));
        let solo = super::solo_versus(all.clone());
        let left_out: Vec<&str> = all
            .iter()
            .filter(|m| !solo.iter().any(|s| s.stem == m.stem))
            .map(|m| m.stem.as_str())
            .collect();
        assert_eq!(
            left_out,
            [
                "Glitter_Pass",
                "Iron_Fields",
                "TBoW-Fallfire_Wastes",
                "Winterlight_Peak_Special"
            ]
        );
        assert!(solo.iter().all(|m| m.coop), "computer seats are offered");
    }

    /// MAP-01-15 (lane versus226): a versus map's map-list entry carries its sections by team
    /// limit: Ankbrand's 2-team section is 4 starts in teams [1, 1, 2, 2]; The_Pit's 2-team
    /// section 8 starts (4 + 4) and its 4-team section 8 starts (2 + 2 + 2 + 2), with no 3-team
    /// section; Ashvale's 2-team section 6 starts (3 + 3); Fallfire_Wastes 2 starts for 2 teams
    /// and 3 for 3 teams. A free game map has no sections and keeps its list.
    #[test]
    fn the_versus_maps_carry_their_section_teams() {
        let (Some(corpus), Some(install)) = (
            corpus(),
            std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from),
        ) else {
            println!("skip: no corpus/install");
            return;
        };
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok();
        let tables = db
            .as_ref()
            .map(sf_game::campaign::CampaignTables::from_database)
            .unwrap_or_default();
        let lan = sf_mod::MapSources::new(&[install.clone(), corpus.clone()])
            .folder_of("map/lan")
            .expect("map/lan");
        let all = read_entries(&lan, db.as_ref(), &tables);
        let find = |stem: &str| -> sf_ui::MapEntry {
            all.iter()
                .find(|m| m.stem == stem)
                .unwrap_or_else(|| panic!("{stem}"))
                .clone()
        };
        let teams = |m: &sf_ui::MapEntry, limit: u8| -> Vec<u8> {
            m.seats_for(limit)
                .unwrap_or_default()
                .iter()
                .map(|s| s.team)
                .collect()
        };
        let ank = find("SotP-Ankbrand");
        assert_eq!(teams(&ank, 2), [1, 1, 2, 2]);
        assert_eq!(ank.seats.len(), 4);
        assert_eq!(ank.seat_team(2, 3), 2);
        assert_eq!(ank.team_limits(), vec![2]);
        assert_eq!(
            ank.lobby_team_limit(4),
            2,
            "no 4-team section: the nearest is 2"
        );
        let pit = find("The_Pit");
        assert_eq!(teams(&pit, 2), [1, 1, 1, 1, 2, 2, 2, 2]);
        assert_eq!(teams(&pit, 4), [1, 1, 2, 2, 3, 3, 4, 4]);
        assert!(pit.seats_for(3).is_none(), "The_Pit has no 3-team section");
        assert_eq!(pit.team_limits(), vec![2, 4]);
        assert_eq!(
            pit.seats.len(),
            8,
            "the map's own list is the 2-team section"
        );
        let ash = find("Ashvale");
        assert_eq!(teams(&ash, 2), [1, 1, 1, 2, 2, 2]);
        assert_eq!(ash.seats.len(), 6);
        let fallfire = find("TBoW-Fallfire_Wastes");
        assert_eq!(teams(&fallfire, 2), [1, 2]);
        assert_eq!(teams(&fallfire, 3), [1, 2, 3]);
        assert_eq!(fallfire.team_limits(), vec![2, 3]);
        assert_eq!(fallfire.lobby_team_limit(4), 3);
        // A free game map (the co-op list) has no sections: its three starts stay its seats.
        let free = sf_mod::MapSources::new(&[install, corpus])
            .folder_of("map/lanfreegame")
            .expect("map/lanfreegame");
        let coop = read_entries(&free, db.as_ref(), &tables);
        let first = coop
            .iter()
            .find(|m| m.seats.len() == 3 && !m.has_sections())
            .expect("a co-op map with three starts");
        assert!(!first.has_sections());
        assert_eq!(first.seats.len(), 3);
        assert!(first.seats.iter().all(|s| s.team == 0));
        assert_eq!(first.seats_for(2).map(|s| s.len()), Some(3));
        assert_eq!(first.lobby_team_limit(4), 4);
    }

    /// DOC-06: the LAN/versus list takes the mods' `map/lan` maps - a folder mod's and a packed
    /// mod's - the way the free-game list takes `map/lanfreegame`. Before this the list read only
    /// the install's and the corpus's folder, so a mod's versus map was on no list at all.
    #[test]
    fn a_mods_versus_map_is_a_lan_source() {
        let Some(corpus) = corpus() else {
            println!("skip: no corpus");
            return;
        };
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: no install");
            return;
        };
        let base = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/freegame-r60");
        let loose = base.join(format!("lan_loose_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&loose);
        let mapdir = write_races_fixture(&loose, &corpus);
        let bytes = std::fs::read(mapdir.join("Mod_Races_789.map")).unwrap();
        let lan = mapdir
            .parent()
            .map(|p| p.join("lan"))
            .expect("the fixture's map folder");
        std::fs::create_dir_all(&lan).unwrap();
        std::fs::write(lan.join("Mod_Races_789.map"), &bytes).unwrap();
        let set = sf_mod::ModSet::resolve(&loose);
        // The same mod now has both folder kinds; the folder argument picks the LAN one.
        let sources = super::mod_map_sources(&set, "lan");
        assert_eq!(sources.len(), 1, "{sources:?}");
        assert_eq!(sources[0].0, "races789");
        assert!(sources[0].1.ends_with("lan"));
        assert!(super::mod_map_sources(&set, "lanfreegame")[0]
            .1
            .ends_with("lanfreegame"));
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok();
        let tables = db
            .as_ref()
            .map(sf_game::campaign::CampaignTables::from_database)
            .unwrap_or_default();
        let entries = read_entries(&sources[0].1, db.as_ref(), &tables);
        assert_eq!(entries.len(), 1);
        // Seats are what the lobby needs: a versus map without start markers is not offered.
        assert_eq!(entries[0].seats.len(), 3);

        // And a packed mod's `map/lan` map is found too (the pack is unpacked to the cache).
        let root = base.join(format!("lan_packed_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let pack = sf_mod::package::build(
            "lanpack",
            "1.0.0",
            None,
            vec![
                (
                    "sfmod.json".to_string(),
                    br#"{ "id": "lanpack", "name": "Packed versus map", "version": "1.0.0" }"#
                        .to_vec(),
                ),
                ("map/lan/Mod_Races_789.map".to_string(), bytes),
            ],
        )
        .unwrap();
        std::fs::write(root.join("lanpack.ofpak"), pack).unwrap();
        std::fs::write(
            root.join("mods.json"),
            r#"{ "mods": [ { "id": "lanpack", "path": "lanpack.ofpak" } ] }"#,
        )
        .unwrap();
        let set = sf_mod::ModSet::resolve(&root);
        let sources = super::mod_map_sources(&set, "lan");
        assert_eq!(sources.len(), 1, "{sources:?}");
        assert_eq!(sources[0].0, "lanpack");
        assert_eq!(
            read_entries(&sources[0].1, db.as_ref(), &tables).len(),
            1,
            "the packed versus map reads"
        );
        let _ = std::fs::remove_dir_all(&loose);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Generate the scenario fixture (`ui_races789.scn` points OPENFORCE_MODS_ROOT at it). Run
    /// before the scenario: `cargo test -p openforce generate_races_789_fixture -- --ignored`.
    #[test]
    #[ignore = "generator: writes target/devmenu-r60/mods_races789 for the scenario"]
    fn generate_races_789_fixture() {
        let Some(corpus) = corpus() else {
            println!("skip: no corpus");
            return;
        };
        let out =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/devmenu-r60/mods_races789");
        let _ = std::fs::remove_dir_all(&out);
        write_races_fixture(&out, &corpus);
        println!("wrote {}", out.display());
    }

    #[test]
    fn a_mods_free_game_maps_are_listed_with_the_mods_races() {
        let Some(corpus) = corpus() else {
            println!("skip: no corpus");
            return;
        };
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: no install");
            return;
        };
        let out = std::env::temp_dir().join(format!("races789_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&out);
        let mapdir = write_races_fixture(&out, &corpus);
        let set = sf_mod::ModSet::resolve(&out);
        assert_eq!(set.ids(), vec!["races789".to_string()]);
        let roots = set.named_loose_roots();
        assert!(
            roots.iter().any(
                |(id, root)| id == "races789" && root.join("map").join("lanfreegame") == mapdir
            ),
            "the mod's map folder is among the named roots: {roots:?}"
        );
        let db = set
            .load_database(&install.join("data").join("GameData.cff"))
            .expect("the shipped database with the mod folded in");
        let tables = sf_game::campaign::CampaignTables::from_database(&db);
        let entries = read_entries(&mapdir, Some(&db), &tables);
        assert_eq!(entries.len(), 1);
        let races: Vec<u8> = entries[0].seats.iter().map(|s| s.race).collect();
        assert_eq!(&races[..3], &[7, 8, 9], "the seats of races 7, 8 and 9");
        assert_eq!(entries[0].seats[1].label, "Ogres");
        let _ = std::fs::remove_dir_all(&out);
    }

    /// R7: every free-game seat holds a plan board - the lobby avatar's own, else the free-game
    /// template's. An imported or created hero (no template) plays the seat's board, so its Build
    /// window opens; an imported hero outside a free game keeps no board (PLAY-01-10).
    #[test]
    fn a_free_games_seat_always_holds_a_plan_board() {
        let board = |first: u16| sf_game::rts::PlanKit {
            buildings: vec![(0, vec![first])],
            units: vec![(0, vec![first + 1])],
        };
        let hero = |plans: sf_game::rts::PlanKit| TemplateHero {
            choice: sf_game::AvatarChoice::default(),
            kit: sf_game::StarterKit::default(),
            abilities: Vec::new(),
            plans,
            wallet_copper: 0,
        };
        let chosen = hero(board(279));
        let seat = hero(board(263));
        // The lobby's own avatar: its board.
        let got = free_game_plans(Some(&chosen), Some(&seat)).expect("the chosen board");
        assert_eq!(got.buildings[0].1, vec![279]);
        // An imported or created hero has no template: the seat's board (the ready-made avatar's
        // 24 plans in the playtest, not an empty board).
        let got = free_game_plans(None, Some(&seat)).expect("the seat's board");
        assert_eq!(got.buildings[0].1, vec![263]);
        // A template without a `[Plans]` block falls back the same way.
        let empty = hero(sf_game::rts::PlanKit::default());
        let got = free_game_plans(Some(&empty), Some(&seat)).expect("the seat's board");
        assert_eq!(got.buildings[0].1, vec![263]);
        // Nothing to give: no board (the caller applies nothing).
        assert!(free_game_plans(None, None).is_none());
    }

    /// R4: the free-game nav's back arrow goes one page back - the stage to the map list, the
    /// setup page to the menu (the playtest's arrow left the game from the stage).
    #[test]
    fn the_nav_back_arrow_goes_one_page_back() {
        assert_eq!(super::nav_back(true), super::NavBack::ToSetup);
        assert_eq!(super::nav_back(false), super::NavBack::ToMenu);
    }

    /// FACTION-01: the editor's copy of the human race (the `faction22_copy` fixture, generated by
    /// `cargo test -p editor --bin editor generate_copied_faction_fixture -- --ignored`) plays
    /// the human engine tables, and a free game's board gives its workers the copy's own plans on
    /// the human shelf - not the human ones, and not the elf ones a dangling shipped board item
    /// would have named. Skips without the fixture.
    #[test]
    fn a_copied_factions_workers_read_its_own_plans() {
        let root =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/faction22/mods_faction22");
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from) else {
            println!("skip: no install");
            return;
        };
        if !root.join("mods.json").is_file() {
            println!("skip: no faction22 fixture");
            return;
        }
        let set = sf_mod::ModSet::resolve(&root);
        let db = set
            .load_database(&install.join("data").join("GameData.cff"))
            .unwrap();
        let catalog = sf_game::rts::RtsCatalog::from_database(&db);
        let copy = catalog.faction(7).expect("the copy's faction");
        assert_eq!(copy.engine_race, 1);
        assert_eq!(
            catalog.engine_building(97),
            4,
            "the copied woodcutter's hut"
        );
        // The copied units and upgrades name their engine rows (chunks 2034/2035): the recruit 7
        // is 543, the titan 11 is 1099, the titan upgrade 55 is the engine's 1.
        assert_eq!(catalog.engine_unit(7), 543);
        assert_eq!(catalog.own_unit(7, 1099), 11);
        assert_eq!(catalog.engine_unit(11), 1099);
        assert_eq!(catalog.engine_upgrade(55), 1);
        assert_eq!(catalog.own_upgrade(7, 43), 62);
        // The selection cell shows the human recruit's picture, not the red-cross dummy a unit
        // id outside the UiTypes table drew before.
        assert_eq!(
            sf_ui::rtspanel::unit_picture(sf_ui::rtspanel::PictureFigure {
                unit_id: 7,
                engine_unit_id: catalog.engine_unit(7),
                hero: false,
                worker: false,
                race: 7,
            }),
            Some(sf_ui::rtspanel::UnitPicture::Unit("human_recruit"))
        );
        let mut world = sf_game::World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        world.rts.catalog = Some(std::sync::Arc::new(catalog));
        world.give_faction_plans(1);
        let plans = world.building_plans(1, 7);
        assert!(plans.contains(&97), "{plans:?}");
        assert!(
            plans.iter().all(|b| copy.buildings.contains(b)),
            "only the copy's buildings: {plans:?}"
        );
        assert!(!world.unit_plans(1, 7).is_empty());
        // The human row of the same shelf holds none of the copy's plans.
        assert!(world
            .building_plans(1, 1)
            .iter()
            .all(|b| !copy.buildings.contains(b)));
    }
}

/// SIM-27's census, over **every** shipped free-game map: the NPC buildings a free game's win
/// test scans are the map's own buildings, and every one of them is in the record table.
///
/// The engine's win test reads the `0x34`-stride object table (`0x006DA390`, the 52-byte building
/// record = [`sf_game::rts::RtsState::records`]) for a building with **owner 0** whose relation
/// race is hostile. A free-game map's buildings come from its chunk `0x0B`
/// (`sf_game::buildings::Buildings::from_map`, owner 0 there) - the platform scripts place none:
/// no shipped `script\**` Lua calls a building creator (searched: no `AddBuilding`,
/// `CreateBuilding` or `CreateObject` call in the 10,523 official Lua files), and the script
/// surface has no such binding (`AddBuilding` 0x0067A2A0 is parked, 0 uses). So the census asks
/// the one question the win test depends on: does every map building reach the record table?
#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod map_census_tests {
    use std::path::PathBuf;

    /// The corpus's free-game folder when it has one, else the install's.
    fn map_folder() -> Option<PathBuf> {
        let dir = |name: &str| {
            std::env::var_os(name)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        let corpus = dir("SPELLFORCE_CORPUS").map(|p| p.join("map").join("lanfreegame"));
        let install = dir("SPELLFORCE_INSTALL").map(|p| p.join("map").join("lanfreegame"));
        corpus
            .into_iter()
            .chain(install)
            .find(|candidate| candidate.is_dir())
    }

    #[test]
    fn every_free_game_maps_buildings_are_in_the_record_table() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            println!("skip: no install");
            return;
        };
        let Some(dir) = map_folder() else {
            println!("skip: no map\\lanfreegame");
            return;
        };
        let mut paths: Vec<PathBuf> = std::fs::read_dir(&dir)
            .expect("the free-game map folder")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("map")))
            .collect();
        paths.sort();
        assert!(
            paths.len() >= 60,
            "the shipped free-game list ({} maps in {})",
            paths.len(),
            dir.display()
        );
        // The real catalogue, as a free game's build loads it.
        let catalogs = crate::play::Catalogs::load(Some(&install)).expect("the install's catalogs");
        let (mut maps, mut with_buildings, mut total, mut npc) = (0usize, 0usize, 0usize, 0usize);
        let mut kinds: std::collections::BTreeMap<(u8, u16), usize> =
            std::collections::BTreeMap::new();
        for path in &paths {
            let world = crate::play::build_world(path, &catalogs)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
                .world;
            maps += 1;
            let placed = world.buildings.len();
            if placed > 0 {
                with_buildings += 1;
            }
            for (index, building) in world.buildings.iter() {
                let record = world.rts.records.get(&index).unwrap_or_else(|| {
                    panic!(
                        "{}: building {index} (kind {}) is not in the record table",
                        path.display(),
                        building.kind
                    )
                });
                assert_eq!(
                    record.owner,
                    building.owner,
                    "{}: building {index}'s owner",
                    path.display()
                );
                assert_eq!(
                    record.kind,
                    building.kind,
                    "{}: building {index}'s kind",
                    path.display()
                );
                assert!(
                    record.health > 0,
                    "{}: building {index} stands with life",
                    path.display()
                );
                *kinds.entry((building.kind, building.owner)).or_default() += 1;
                total += 1;
                if building.owner == 0 {
                    npc += 1;
                }
            }
        }
        println!(
            "census: {maps} free-game maps, {with_buildings} with buildings, {total} building records \
             ({npc} owner-0 / NPC); kinds {kinds:?}"
        );
        assert!(
            with_buildings >= maps / 2,
            "most free-game maps place buildings ({with_buildings} of {maps})"
        );
        assert!(npc > 0, "the shipped maps place NPC (owner-0) buildings");
        assert_eq!(
            npc, total,
            "a map's buildings are the NPC side (chunk 0x0B)"
        );
    }
}
