// SPDX-License-Identifier: GPL-3.0-or-later
//! A skirmish match (`SF2-AI-SKIRMISH`): the lobby's slots on a player-against-player map, the
//! session start that turns them into players, the match loop with the computer players and its
//! save.
//!
//! A PvP map carries no Lua script (`SF2-SKIRMISH-MAPDATA`): the start is its teams, its kits and
//! one placeholder hall per slot. The session start walks the slots (`src: 0x007A72E0 [decomp]`):
//! a closed slot loses its hall, every other slot gets its race's headquarters in the hall's place
//! (`src: 0x007A7090 [decomp]`) and its kit transferred (`src: 0x007E4A20 [decomp]`) - the kit's
//! goods are the start stock and its activation word switches a computer player's clan on. A
//! computer player is a clan whose level parameter comes from the slot (`src: 0x00A3AE50
//! [decomp]`); no avatar is spawned in this game mode.
//!
//! The engine's own end rule runs in the world (`SF2-SKIRMISH-ENDRULE`): every open slot is a
//! side; [`sf2_game::World::match_sides`] says who is out and who won.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::rc::Rc;

use sf2_ai::brain::tech::RACES;
use sf2_ai::{Ai, GameMode};
use sf2_data::ai::ClanParameter;
use sf2_data::layers::LayerStack;
use sf2_game::{LoadError, Product, Rng, World};
use sf2_script::{GameWorld, ScriptMain};

use crate::campaign::{file_key, Files};
use crate::{read_tech_book, SaveError};

/// The fewest open slots, and teams among them, a match starts with
/// (`src: 0x005BE6F0 [decomp]`).
pub const MIN_SLOTS: usize = 2;

/// A lobby slot's type (`+0x28` of the session entry: 1 human, 2 computer, 4 closed).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SlotKind {
    /// A person plays it.
    Human,
    /// The computer plays it.
    Computer,
    /// Nobody does: its hall leaves the map.
    Closed,
}

/// One slot of the lobby.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkirmishSlot {
    /// The map's player the slot plays, as its team table links it (`pl_Player 1`).
    pub player: String,
    /// Who plays it.
    pub kind: SlotKind,
    /// The engine's race code (`SF2-AI-RACES`).
    pub race: u8,
    /// The level the slot's player starts with; a computer player's clan parameter 4 is read from
    /// it (`SF2-AI-SKIRMISH`).
    pub level: u16,
}

/// Why a match could not be set up. Nothing is left behind.
#[derive(Debug)]
pub enum SkirmishError {
    /// The map file cannot be read.
    MissingMap(String),
    /// The map did not parse.
    BadMap(String),
    /// The world could not be built.
    World(LoadError),
    /// The AI files did not parse.
    AiData(String),
    /// A slot names a player no team of the map links with a kit.
    NoSuchSlot(String),
    /// Two slots name the same player.
    SlotTwice(String),
    /// A slot's race has no headquarters.
    NoSuchRace(u8),
    /// A kit carries no placeholder hall to put the headquarters on.
    NoStartHall(String),
    /// Fewer than two slots are open (the lobby's "NoEnemys").
    NoEnemies,
    /// The open slots are all on one team (the lobby's "WrongTeams").
    WrongTeams,
    /// A save of the match did not load.
    Save(SaveError),
}

impl fmt::Display for SkirmishError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingMap(map) => write!(f, "the map {map} cannot be read"),
            Self::BadMap(why) => write!(f, "the map did not parse: {why}"),
            Self::World(why) => write!(f, "the world could not be built: {why}"),
            Self::AiData(why) => write!(f, "the computer player's data did not parse: {why}"),
            Self::NoSuchSlot(player) => write!(f, "the map has no start slot for {player}"),
            Self::SlotTwice(player) => write!(f, "two slots play {player}"),
            Self::NoSuchRace(code) => write!(f, "race {code} has no headquarters"),
            Self::NoStartHall(kit) => write!(f, "the kit {kit} names no placeholder hall"),
            Self::NoEnemies => f.write_str("a match needs two open slots"),
            Self::WrongTeams => f.write_str("a match needs two teams"),
            Self::Save(why) => why.fmt(f),
        }
    }
}

impl Error for SkirmishError {}

impl From<SaveError> for SkirmishError {
    fn from(why: SaveError) -> Self {
        Self::Save(why)
    }
}

/// A skirmish match being played.
pub struct SkirmishGame {
    stack: Rc<LayerStack>,
    image: Vec<u8>,
    game: GameWorld,
    /// The match has no script; the empty script state keeps the save's one layout.
    main: ScriptMain,
    ai: Ai,
    seed: u64,
}

impl SkirmishGame {
    /// Set a match up on a PvP map, in the engine's order (`SF2-AI-SKIRMISH`).
    ///
    /// # Errors
    ///
    /// [`SkirmishError`] names what did not fit.
    pub fn start(
        stack: Rc<LayerStack>,
        files: &Files,
        map: &str,
        product: Product,
        slots: &[SkirmishSlot],
        seed: u64,
    ) -> Result<Self, SkirmishError> {
        let image =
            files(&file_key(map)).ok_or_else(|| SkirmishError::MissingMap(map.to_owned()))?;
        let mut world = fresh_world(&image, &stack, product)?;
        world.seed_rng(Rng::from_words(
            (seed & 0xFFFF) as u16,
            ((seed >> 16) & 0xFFFF) as u16,
            ((seed >> 32) & 0xFFFF) as u16,
        ));
        let slots = resolve(&world, slots)?;
        let book = read_tech_book(&stack, files).map_err(SkirmishError::AiData)?;
        let mut ai = Ai::new(book, GameMode::Skirmish, (seed & 0xFFFF) as u16);
        let mut sides: Vec<(String, u16)> = Vec::new();
        for slot in &slots {
            let player = slot.slot.player.as_str();
            if slot.slot.kind == SlotKind::Closed {
                world.close_start_slot(&slot.kit);
                continue;
            }
            let computer = slot.slot.kind == SlotKind::Computer;
            let level = u16::try_from(level_parameter(slot.slot.level)).unwrap_or(u16::MAX);
            sides.push((player.to_owned(), level));
            if computer {
                // The clan is made first; its constructor reads the level in this game mode.
                let level = level_parameter(slot.slot.level);
                world
                    .clan_state_or_insert(player)
                    .params
                    .set_parameter(ClanParameter::Level, level);
                ai.seats.add(player);
            }
            let start =
                world.start_slot(Some(&stack), player, &slot.kit, Some(slot.headquarters), "");
            if start.headquarters.is_none() {
                return Err(SkirmishError::NoStartHall(slot.kit.clone()));
            }
            if let Some(transfer) = start.team.filter(|_| computer) {
                world.activate_by_kit(player, &transfer);
            }
        }
        // Each player object arms its end check when it is made (`SF2-SKIRMISH-ENDRULE`).
        world.start_end_check(&sides);
        Ok(Self {
            game: GameWorld::with_stack(world, Rc::clone(&stack)),
            stack,
            image,
            main: ScriptMain::new(seed),
            ai,
            seed,
        })
    }

    /// The match's world.
    #[must_use]
    pub fn game(&self) -> &GameWorld {
        &self.game
    }

    /// The match's world, for commands.
    pub fn game_mut(&mut self) -> &mut GameWorld {
        &mut self.game
    }

    /// The computer players.
    #[must_use]
    pub fn ai(&self) -> &Ai {
        &self.ai
    }

    /// One 100 ms step: the computer players decide, then the world moves (the script step ends
    /// with the world's tick, `SF2-SCRIPT-WORLD-CLOCK`).
    pub fn step(&mut self) {
        self.ai.drive(self.game.world_mut());
        self.game.step(&mut self.main);
    }

    /// `(world, computer players)` hashes.
    #[must_use]
    pub fn hashes(&self) -> (u64, u64) {
        (self.game.world().state_hash(), self.ai.state_hash())
    }

    /// Save the match (`SF2-SAVE-AI`).
    #[must_use]
    pub fn save(&self) -> Vec<u8> {
        crate::save_with_ai(&self.game, &self.main, &self.image, Some(&self.ai))
    }

    /// Load a match saved on `map`.
    ///
    /// # Errors
    ///
    /// [`SkirmishError`] names what did not fit.
    pub fn load(&self, bytes: &[u8], files: &Files) -> Result<Self, SkirmishError> {
        let book = read_tech_book(&self.stack, files).map_err(SkirmishError::AiData)?;
        let mut ai = Ai::new(book, GameMode::Skirmish, (self.seed & 0xFFFF) as u16);
        let mut main = ScriptMain::new(self.seed);
        let game = crate::load_with_ai(
            bytes,
            &self.image,
            Rc::clone(&self.stack),
            &mut main,
            &mut ai,
        )?;
        Ok(Self {
            stack: Rc::clone(&self.stack),
            image: self.image.clone(),
            game,
            main,
            ai,
            seed: self.seed,
        })
    }
}

/// Clan parameter 4 of a computer player in this game mode: `(level + 1) * 3 / 5`
/// (`src: 0x007DD360 -> 0x007C8560 [decomp]`).
#[must_use]
pub fn level_parameter(level: u16) -> u32 {
    (u32::from(level) + 1) * 3 / 5
}

fn fresh_world(image: &[u8], stack: &LayerStack, product: Product) -> Result<World, SkirmishError> {
    let map = sf2_map::Map::parse(image).map_err(|e| SkirmishError::BadMap(e.to_string()))?;
    World::load(&map, stack, product).map_err(SkirmishError::World)
}

/// A slot with what the map and the race tables give it.
struct Resolved<'a> {
    slot: &'a SkirmishSlot,
    kit: String,
    headquarters: u16,
}

/// Check the slots against the map and the lobby's start rule.
fn resolve<'a>(
    world: &World,
    slots: &'a [SkirmishSlot],
) -> Result<Vec<Resolved<'a>>, SkirmishError> {
    let mut seen = BTreeSet::new();
    let mut teams = BTreeSet::new();
    let mut open = 0usize;
    let mut out = Vec::with_capacity(slots.len());
    for slot in slots {
        if !seen.insert(slot.player.as_str()) {
            return Err(SkirmishError::SlotTwice(slot.player.clone()));
        }
        let (team, kit) = world
            .teams()
            .iter()
            .flat_map(|team| team.links.iter().map(move |link| (team.kind, link)))
            .find(|(_, link)| link.player == slot.player && !link.kit.is_empty())
            .map(|(team, link)| (team, link.kit.clone()))
            .ok_or_else(|| SkirmishError::NoSuchSlot(slot.player.clone()))?;
        let headquarters = if slot.kind == SlotKind::Closed {
            0
        } else {
            open += 1;
            teams.insert(team);
            RACES
                .iter()
                .find(|race| race.code == slot.race)
                .map(|race| race.headquarters)
                .ok_or(SkirmishError::NoSuchRace(slot.race))?
        };
        out.push(Resolved {
            slot,
            kit,
            headquarters,
        });
    }
    if open < MIN_SLOTS {
        return Err(SkirmishError::NoEnemies);
    }
    if teams.len() < MIN_SLOTS {
        return Err(SkirmishError::WrongTeams);
    }
    Ok(out)
}
