// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign driver (`SF2-WORLD-TRAVEL`): a new game on the campaign's first map, travel between
//! platforms with the player's data carried and every visited platform kept, and the save of all
//! of it.
//!
//! The order of a switch is the original's (`src: 0x0060E570 [decomp]`): the player's data is
//! taken, the player's figures leave the platform, the platform is stored in the working set, and
//! the target is loaded - restored from the working set when the map was visited, built from the
//! map file otherwise. A stored platform is OpenForce's own save of it ([`crate::save`]), so a
//! restore rebuilds the scripts and patches the saved state in (`SF2-SAVE-REBUILD`), as the
//! original restores its machines from the stream.
//!
//! The computer players are part of the platform (`SF2-AI-CAMPAIGN`): their clans are entities of
//! the map, so a stored platform keeps its seats and brain state and gives them back.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;
use std::rc::Rc;

use sf2_ai::{Ai, GameMode, TechBook};
use sf2_data::layers::LayerStack;
use sf2_game::codec::{Reader, Writer};
use sf2_game::{
    new_game_map, new_game_template, template_id_in, LoadError, TravelRequest, World,
    DEFAULT_PLAYER,
};
use sf2_pak::products::Campaign;
use sf2_script::{GameWorld, MapBuild, ScriptHost, ScriptMain};

use crate::{checksum, read_tech_book, SaveError};

/// The first bytes of a campaign save.
pub const CAMPAIGN_MAGIC: [u8; 4] = *b"OF2C";
/// The version of the campaign container.
pub const CAMPAIGN_VERSION: u32 = 1;

/// Where the campaign reads files: the key is install-relative, lower case, with backslashes and
/// no leading `.\` ([`file_key`]).
pub type Files = Rc<dyn Fn(&str) -> Option<Vec<u8>>>;

/// The key a path is read by: lower case, backslashes, no leading `.\`, no trailing dots or spaces
/// in a segment (`SF2-PAK-MOUNT`).
#[must_use]
pub fn file_key(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_owned();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

/// The folder a map file lives in, spelled as the map names it:
/// `base/map/campaign/p301_iron_fields.map` -> `base\map\campaign\p301_iron_fields`. The map's
/// `camera\` takes sit beside it (`SF2-CUT-TRACK`).
fn map_folder(map: &str) -> String {
    let normal = map.replace('/', "\\");
    let normal = normal.strip_prefix(".\\").unwrap_or(&normal);
    normal
        .strip_suffix(".map")
        .or_else(|| normal.strip_suffix(".MAP"))
        .unwrap_or(normal)
        .to_owned()
}

/// Why a campaign step failed. A failed step leaves the game as it was.
#[derive(Debug)]
pub enum CampaignError {
    /// The campaign's first map is not known.
    NoFirstMap(Campaign),
    /// The campaign's new-game player template is not known or cannot be read.
    NoTemplate(Campaign),
    /// A map file the campaign needs cannot be read.
    MissingMap(String),
    /// The map did not parse.
    BadMap(String),
    /// The world could not be built.
    World(LoadError),
    /// The target map has no portal point of this name.
    NoPoint {
        /// The map.
        map: String,
        /// The point.
        point: String,
    },
    /// A stored platform or save did not load.
    Save(SaveError),
    /// The computer player's data files did not parse.
    AiData(String),
}

impl fmt::Display for CampaignError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFirstMap(campaign) => {
                write!(f, "the first map of {} is not known", campaign.name())
            }
            Self::NoTemplate(campaign) => {
                write!(f, "the player template of {} is not known", campaign.name())
            }
            Self::MissingMap(map) => write!(f, "the map {map} cannot be read"),
            Self::BadMap(why) => write!(f, "the map did not parse: {why}"),
            Self::World(why) => write!(f, "the world could not be built: {why}"),
            Self::NoPoint { map, point } => write!(f, "{map} has no portal point {point}"),
            Self::Save(why) => why.fmt(f),
            Self::AiData(why) => write!(f, "the computer player's data did not parse: {why}"),
        }
    }
}

impl Error for CampaignError {}

impl From<SaveError> for CampaignError {
    fn from(why: SaveError) -> Self {
        Self::Save(why)
    }
}

/// One leg of the campaign's path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Journey {
    /// The map left; empty for the start.
    pub from: String,
    /// The map reached.
    pub to: String,
    /// The portal point.
    pub point: String,
    /// Was the target restored from the working set (visited before)?
    pub restored: bool,
}

/// What a campaign needs to build maps.
#[derive(Clone)]
struct Setup {
    campaign: Campaign,
    stack: Rc<LayerStack>,
    files: Files,
    seed: u64,
    book: TechBook,
}

impl Setup {
    /// The computer player of a platform: its book, a seat for every computer player of the
    /// world, the campaign's game mode and the session's seed.
    fn ai(&self, world: &World) -> Ai {
        let mut ai = self.empty_ai();
        ai.seat_computers(world);
        ai
    }

    /// A computer player with no seats, to load a stored platform's into.
    fn empty_ai(&self) -> Ai {
        let seed = (self.seed & 0xFFFF) as u16;
        Ai::new(self.book.clone(), GameMode::Campaign, seed)
    }

    fn read_map(&self, map: &str) -> Result<Vec<u8>, CampaignError> {
        (self.files)(&file_key(map)).ok_or_else(|| CampaignError::MissingMap(map.to_owned()))
    }

    /// The game with the speech files that time its cutscene lines
    /// (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`) and the map's `.tak` files that give a camera take its
    /// duration and its sampled placement (`SF2-CUT-TAKEDUR`, `SF2-CUT-CAMERA`).
    ///
    /// A take's file is `camera\<name>.tak` in the map's folder; the dialog takes
    /// (`base\script\dialogcameratakes\`) are the fallback the `CameraTakePlay` classes read.
    fn voiced(&self, map: &str, mut game: GameWorld) -> GameWorld {
        let files = Rc::clone(&self.files);
        game.set_speech_files(Rc::new(move |key| files(&file_key(key))));
        let folder = map_folder(map);
        let files = Rc::clone(&self.files);
        game.set_take_files(Rc::new(move |key| {
            // The parameter layer (`ktCameraFileParam`, `ktDialogCameraFileParam`) hands the
            // world a whole path ending in `.tak`; take it as it is.
            let direct = file_key(key);
            if direct.ends_with(".tak") {
                if let Some(bytes) = files(&direct) {
                    return Some(bytes);
                }
            }
            // A bare name still resolves: the map's `camera\` folder first, then the dialog takes.
            let name = key
                .rsplit(['\\', '/'])
                .next()
                .unwrap_or(key)
                .trim_end_matches(".tak")
                .to_ascii_lowercase();
            files(&file_key(&format!("{folder}\\camera\\{name}.tak"))).or_else(|| {
                files(&file_key(&format!(
                    "base\\script\\dialogcameratakes\\{name}.tak"
                )))
            })
        }));
        game
    }

    /// A script host with the map's machines built, in the engine's order (`SF2-SCRIPT-BOOT`).
    fn host(&self, map: &str, image: &[u8]) -> (ScriptHost, Vec<String>) {
        let folder = map_folder(map);
        let stem = folder.rsplit('\\').next().unwrap_or(&folder);
        let id: u32 = stem
            .trim_start_matches(['p', 'P'])
            .chars()
            .take_while(char::is_ascii_digit)
            .collect::<String>()
            .parse()
            .unwrap_or(0);
        let script = |name: &str| format!("{folder}\\script\\{name}.lua");
        let has = |path: &str| (self.files)(&file_key(path)).is_some();
        let platform = script(&format!("_{stem}"));
        let patch = script("_scriptsavegamepatch");
        let list = script(&format!("_{stem}_ScriptList"));
        let mut host = ScriptHost::new(self.seed);
        let files = Rc::clone(&self.files);
        host.set_file_source(move |path| files(&file_key(path)));
        let map_path = format!("{folder}.map");
        // A campaign platform below id 400 has its script list loaded by the engine, the addon
        // platforms load it themselves (`SF2-SCRIPT-BOOT`).
        let report = host.build_map(&MapBuild {
            platform: &platform,
            tag: &format!("_{stem}"),
            script_list: id < 400 && has(&list),
            map: &map_path,
            map_bytes: Some(image),
            patch: has(&patch).then_some(patch.as_str()),
        });
        (host, report.failures)
    }

    /// A fresh world of the map, with its layer stack attached.
    fn fresh_world(&self, image: &[u8]) -> Result<World, CampaignError> {
        let map = sf2_map::Map::parse(image).map_err(|e| CampaignError::BadMap(e.to_string()))?;
        World::load(&map, &self.stack, self.campaign.product()).map_err(CampaignError::World)
    }
}

/// A platform in the working set: the map and OpenForce's save of it.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Platform {
    map: String,
    save: Vec<u8>,
}

/// The tutorial choice of the Shadow Wars new-game page. The page offers two entries and
/// preselects the full one (`src: 0x00580500, 0x0057E790 [decomp]`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Tutorial {
    /// The full tutorial.
    #[default]
    Full,
    /// No tutorial.
    Off,
}

/// The map flags the session start writes for the tutorial choice, before any script step
/// (`SF2-WORLD-NEWGAME-TUTORIAL`, `src: 0x007A72E0 [decomp]`): without them P301's script never
/// leaves its first state. Only the Shadow Wars page was read; other campaigns get none.
pub fn set_tutorial(
    campaign: Campaign,
    choice: Tutorial,
    main: &mut ScriptMain,
    game: &mut GameWorld,
) {
    if campaign != Campaign::ShadowWars {
        return;
    }
    let second = match choice {
        Tutorial::Full => "mf_P301_MoreTutorial",
        Tutorial::Off => "mf_P301_NoTutorial",
    };
    for name in ["mf_P301_Tutorial", second] {
        main.set_value("", name, 1, game);
    }
}

/// A campaign being played.
pub struct CampaignGame {
    setup: Setup,
    map: String,
    image: Vec<u8>,
    game: GameWorld,
    host: ScriptHost,
    /// The current platform's computer players (`SF2-AI-CAMPAIGN`).
    ai: Ai,
    /// Visited platforms by [`file_key`]; the current one is not in it.
    visited: BTreeMap<String, Platform>,
    journey: Vec<Journey>,
    failures: Vec<String>,
}

impl CampaignGame {
    /// A new campaign: its first map, built on the campaign's product, with the avatar there
    /// before the scripts run (`SF2-WORLD-AVATAR`, `SF2-WORLD-TRAVEL`). `template` is the player
    /// template of chunk 9029 (`None`: the one the campaign's new-game dialog names,
    /// [`new_game_template`]). The engine starts the avatar at a session spawn point that was not
    /// traced to a data source; the first portal point of the map **stands in** for it.
    ///
    /// # Errors
    ///
    /// [`CampaignError`] names what is missing.
    pub fn start(
        campaign: Campaign,
        stack: Rc<LayerStack>,
        files: Files,
        seed: u64,
        template: Option<u32>,
    ) -> Result<Self, CampaignError> {
        Self::start_with(campaign, stack, files, seed, template, Tutorial::default())
    }

    /// [`Self::start`] with the tutorial choice of the new-game page
    /// (`SF2-WORLD-NEWGAME-TUTORIAL`).
    ///
    /// # Errors
    ///
    /// [`CampaignError`] names what is missing.
    pub fn start_with(
        campaign: Campaign,
        stack: Rc<LayerStack>,
        files: Files,
        seed: u64,
        template: Option<u32>,
        tutorial: Tutorial,
    ) -> Result<Self, CampaignError> {
        let map = new_game_map(campaign).ok_or(CampaignError::NoFirstMap(campaign))?;
        let book = read_tech_book(&stack, &files).map_err(CampaignError::AiData)?;
        let setup = Setup {
            campaign,
            stack,
            files,
            seed,
            book,
        };
        let image = setup.read_map(map)?;
        let mut world = setup.fresh_world(&image)?;
        let template = template
            .or_else(|| {
                let source = new_game_template(campaign)?;
                let xml = (setup.files)(&file_key(source.dialog))?;
                template_id_in(&String::from_utf8_lossy(&xml), source.key)
            })
            .ok_or(CampaignError::NoTemplate(campaign))?;
        world.start_campaign(&setup.stack, template, world.first_portal_point());
        let (host, failures) = setup.host(map, &image);
        let mut game = setup.voiced(map, GameWorld::with_stack(world, Rc::clone(&setup.stack)));
        set_tutorial(campaign, tutorial, &mut host.main.borrow_mut(), &mut game);
        let ai = setup.ai(game.world());
        Ok(Self {
            setup,
            map: map.to_owned(),
            image,
            game,
            host,
            ai,
            visited: BTreeMap::new(),
            journey: vec![Journey {
                from: String::new(),
                to: map.to_owned(),
                point: String::new(),
                restored: false,
            }],
            failures,
        })
    }

    /// The campaign.
    #[must_use]
    pub fn campaign(&self) -> Campaign {
        self.setup.campaign
    }

    /// The current map, as spelled by whoever named it.
    #[must_use]
    pub fn map(&self) -> &str {
        &self.map
    }

    /// The current platform's world.
    #[must_use]
    pub fn game(&self) -> &GameWorld {
        &self.game
    }

    /// The current platform's world, for commands and rules.
    pub fn game_mut(&mut self) -> &mut GameWorld {
        &mut self.game
    }

    /// The current platform's script host.
    #[must_use]
    pub fn host(&self) -> &ScriptHost {
        &self.host
    }

    /// The current platform's computer players.
    #[must_use]
    pub fn ai(&self) -> &Ai {
        &self.ai
    }

    /// Run one script action against the world, as a machine of the current map would.
    pub fn script_action(&mut self, class: &str, args: &[sf2_script::Arg]) {
        use sf2_script::ScriptWorld;
        self.game.action(class, args);
    }

    /// The keys of the platforms in the working set.
    pub fn visited(&self) -> impl Iterator<Item = &str> {
        self.visited.keys().map(String::as_str)
    }

    /// The scripts that failed to build on the current map.
    #[must_use]
    pub fn build_failures(&self) -> &[String] {
        &self.failures
    }

    /// The path taken so far.
    #[must_use]
    pub fn journey(&self) -> &[Journey] {
        &self.journey
    }

    /// One 100 ms step; a travel request of the human player left by it is carried out. The
    /// computer players decide first (`SF2-AI-STEP`).
    ///
    /// # Errors
    ///
    /// [`CampaignError`] when the travel fails; the step itself has happened and the request is
    /// gone.
    pub fn step(&mut self) -> Result<Option<Journey>, CampaignError> {
        self.ai.drive(self.game.world_mut());
        self.game.step(&mut self.host.main.borrow_mut());
        self.pending_travel()
    }

    /// Carry out a waiting travel request of the human player, if any. Requests of other players
    /// change nothing (only the local player switches the platform, `src: 0x00601930 [decomp]`).
    ///
    /// # Errors
    ///
    /// [`CampaignError`] when the travel fails.
    pub fn pending_travel(&mut self) -> Result<Option<Journey>, CampaignError> {
        let request = self
            .game
            .world_mut()
            .take_travel_requests()
            .into_iter()
            .find(|r| r.player == DEFAULT_PLAYER);
        request.map(|r| self.travel(&r)).transpose()
    }

    /// Switch the platform (`SF2-WORLD-TRAVEL`). A target that is the current map (or empty) moves
    /// the party to the point (`src: 0x0080CB30 [decomp]`).
    ///
    /// # Errors
    ///
    /// [`CampaignError`]; the game is unchanged.
    pub fn travel(&mut self, request: &TravelRequest) -> Result<Journey, CampaignError> {
        let player = request.player.as_str();
        let target = file_key(&request.map);
        let from = self.map.clone();
        let no_point = |map: &str| CampaignError::NoPoint {
            map: map.to_owned(),
            point: request.point.clone(),
        };
        if target.is_empty() || target == file_key(&self.map) {
            let at = self
                .game
                .world()
                .portal_point(&request.point)
                .ok_or_else(|| no_point(&self.map))?;
            let members = self.game.world().party_members(player);
            for id in members {
                self.game.world_mut().teleport(id, at);
            }
            let leg = Journey {
                from: from.clone(),
                to: from,
                point: request.point.clone(),
                restored: false,
            };
            self.journey.push(leg.clone());
            return Ok(leg);
        }

        // Build the target completely before anything of the current platform changes.
        let (map, image, stored) = match self.visited.get(&target) {
            Some(platform) => {
                let image = self.setup.read_map(&platform.map)?;
                (platform.map.clone(), image, Some(platform.save.clone()))
            }
            None => {
                let image = self.setup.read_map(&request.map)?;
                (request.map.clone(), image, None)
            }
        };
        let (host, failures) = self.setup.host(&map, &image);
        let mut ai = self.setup.empty_ai();
        let mut game = match &stored {
            Some(save) => crate::load_with_ai(
                save,
                &image,
                Rc::clone(&self.setup.stack),
                &mut host.main.borrow_mut(),
                &mut ai,
            )?,
            None => GameWorld::with_stack(
                self.setup.fresh_world(&image)?,
                Rc::clone(&self.setup.stack),
            ),
        };
        game = self.setup.voiced(&map, game);
        ai.seat_computers(game.world());
        let at = game
            .world()
            .portal_point(&request.point)
            .ok_or_else(|| no_point(&map))?;

        // The player leaves, the platform goes into the working set, the party arrives.
        let rng = *self.game.world().rng();
        let party = self.game.world_mut().depart(player);
        let save = crate::save_with_ai(
            &self.game,
            &self.host.main.borrow(),
            &self.image,
            Some(&self.ai),
        );
        game.world_mut().seed_rng(rng);
        game.world_mut().arrive(&self.setup.stack, &party, at);
        host.main
            .borrow_mut()
            .carry_players_from(&self.host.main.borrow());

        self.visited.remove(&target);
        self.visited.insert(
            file_key(&from),
            Platform {
                map: from.clone(),
                save,
            },
        );
        self.map = map.clone();
        self.image = image;
        self.game = game;
        self.host = host;
        self.ai = ai;
        self.failures = failures;
        let leg = Journey {
            from,
            to: map,
            point: request.point.clone(),
            restored: stored.is_some(),
        };
        self.journey.push(leg.clone());
        Ok(leg)
    }

    /// Save the campaign: the current platform, the working set of visited platforms and the path.
    #[must_use]
    pub fn save(&self) -> Vec<u8> {
        let mut w = Writer::new();
        w.put(&self.setup.campaign.info().codes.0);
        w.put(&self.setup.seed);
        w.put(&self.map);
        w.put(&crate::save_with_ai(
            &self.game,
            &self.host.main.borrow(),
            &self.image,
            Some(&self.ai),
        ));
        let visited: Vec<(String, Vec<u8>)> = self
            .visited
            .values()
            .map(|p| (p.map.clone(), p.save.clone()))
            .collect();
        w.put(&visited);
        let journey: Vec<((String, String), (String, bool))> = self
            .journey
            .iter()
            .map(|j| {
                (
                    (j.from.clone(), j.to.clone()),
                    (j.point.clone(), j.restored),
                )
            })
            .collect();
        w.put(&journey);
        let payload = w.finish();
        let mut out = Writer::new();
        out.raw(&CAMPAIGN_MAGIC);
        out.put(&CAMPAIGN_VERSION);
        out.put(&checksum(&payload));
        out.raw(&payload);
        out.finish()
    }

    /// The campaign a campaign save belongs to, so that its product can be mounted.
    ///
    /// # Errors
    ///
    /// [`SaveError`] for bytes that are no campaign save.
    pub fn saved_campaign(bytes: &[u8]) -> Result<Campaign, SaveError> {
        let mut r = Reader::new(open_campaign(bytes)?);
        let code: u32 = r.get()?;
        Campaign::from_code(code).ok_or(SaveError::Corrupt("an unknown campaign"))
    }

    /// Load a campaign save. `stack` and `files` are those of [`Self::saved_campaign`]'s product.
    /// Every stored platform's header must read; a platform is verified in full when it is
    /// entered.
    ///
    /// # Errors
    ///
    /// [`CampaignError`] names what did not fit.
    pub fn load(bytes: &[u8], stack: Rc<LayerStack>, files: Files) -> Result<Self, CampaignError> {
        let campaign = Self::saved_campaign(bytes)?;
        let mut r = Reader::new(open_campaign(bytes)?);
        let damaged = |e| CampaignError::Save(SaveError::Damaged(e));
        let _code: u32 = r.get().map_err(damaged)?;
        let seed: u64 = r.get().map_err(damaged)?;
        let map: String = r.get().map_err(damaged)?;
        let current: Vec<u8> = r.get().map_err(damaged)?;
        let stored: Vec<(String, Vec<u8>)> = r.get().map_err(damaged)?;
        let journey: Vec<((String, String), (String, bool))> = r.get().map_err(damaged)?;
        if r.remaining() != 0 {
            return Err(SaveError::Corrupt("bytes after the end").into());
        }
        let mut visited = BTreeMap::new();
        for (map, save) in stored {
            crate::info(&save)?;
            visited.insert(file_key(&map), Platform { map, save });
        }
        let book = read_tech_book(&stack, &files).map_err(CampaignError::AiData)?;
        let setup = Setup {
            campaign,
            stack,
            files,
            seed,
            book,
        };
        let image = setup.read_map(&map)?;
        let (host, failures) = setup.host(&map, &image);
        let mut ai = setup.empty_ai();
        let game = crate::load_with_ai(
            &current,
            &image,
            Rc::clone(&setup.stack),
            &mut host.main.borrow_mut(),
            &mut ai,
        )?;
        let game = setup.voiced(&map, game);
        ai.seat_computers(game.world());
        Ok(Self {
            setup,
            map,
            image,
            game,
            host,
            ai,
            visited,
            journey: journey
                .into_iter()
                .map(|((from, to), (point, restored))| Journey {
                    from,
                    to,
                    point,
                    restored,
                })
                .collect(),
            failures,
        })
    }

    /// The hash of the current platform's computer players, seats and brain state with their
    /// random streams. The clans themselves are part of the world's hash.
    #[must_use]
    pub fn ai_hash(&self) -> u64 {
        self.ai.state_hash()
    }

    /// The hashes of the current platform: `(world, scripts)`.
    #[must_use]
    pub fn hashes(&self) -> (u64, u64) {
        let main: std::cell::Ref<'_, ScriptMain> = self.host.main.borrow();
        (self.game.world().state_hash(), main.state_hash())
    }
}

/// Check a campaign save's container and give its payload.
fn open_campaign(bytes: &[u8]) -> Result<&[u8], SaveError> {
    let mut r = Reader::new(bytes);
    if r.take(CAMPAIGN_MAGIC.len()).ok() != Some(&CAMPAIGN_MAGIC[..]) {
        return Err(SaveError::NotASave);
    }
    let version: u32 = r
        .get()
        .map_err(|_| SaveError::Corrupt("the header is cut short"))?;
    if version != CAMPAIGN_VERSION {
        return Err(SaveError::UnsupportedVersion {
            found: version,
            supported: CAMPAIGN_VERSION,
        });
    }
    let sum: u64 = r
        .get()
        .map_err(|_| SaveError::Corrupt("the header is cut short"))?;
    let payload = bytes
        .get(CAMPAIGN_MAGIC.len() + 4 + 8..)
        .ok_or(SaveError::Corrupt("the header is cut short"))?;
    if checksum(payload) != sum {
        return Err(SaveError::Corrupt("the checksum differs"));
    }
    Ok(payload)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;

    #[test]
    fn a_path_is_read_by_its_normal_key() {
        assert_eq!(
            file_key(".\\base\\map\\Campaign\\P301_Iron_Fields.map"),
            "base\\map\\campaign\\p301_iron_fields.map"
        );
        assert_eq!(
            file_key("base/map/Campaign/x.map"),
            "base\\map\\campaign\\x.map"
        );
    }

    #[test]
    fn bytes_that_are_no_campaign_save_are_refused() {
        assert_eq!(CampaignGame::saved_campaign(b""), Err(SaveError::NotASave));
        assert_eq!(
            CampaignGame::saved_campaign(b"OF2C"),
            Err(SaveError::Corrupt("the header is cut short"))
        );
        let mut w = Writer::new();
        w.raw(&CAMPAIGN_MAGIC);
        w.put(&(CAMPAIGN_VERSION + 1));
        assert!(matches!(
            CampaignGame::saved_campaign(&w.finish()),
            Err(SaveError::UnsupportedVersion { .. })
        ));
    }
}
