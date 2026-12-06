// SPDX-License-Identifier: GPL-3.0-or-later
//! The script host's world, answered by the real [`sf2_game::World`] (`SF2-SCRIPT-WORLD`).
//!
//! [`GameWorld`] implements [`ScriptWorld`] for everything the world can answer **today**:
//! which tagged entities exist and live, where they stand, which players the map has, how many
//! figures and buildings a player owns, `FigureVanish`, the quest book, the players' items and
//! goods, the dialog flags and conversations, the boolean flags (portals, platform travel, figure
//! swapping, fog of war) and the one-time animations and playerkits the scripts ask for, and the
//! clock every timer and time stamp runs on. Whatever the world does not model yet is answered
//! exactly as [`crate::RecordingWorld`] answers it (a condition is false, an action does nothing),
//! and is counted by class so a run reports what was asked and not modelled. The difference
//! between the two worlds is therefore only what is modelled here.
//!
//! One step is a script step followed by a world tick (both are 100 ms, `SF2-WORLD-TICK`,
//! `SF2-SCRIPT-STEP`): [`GameWorld::step`].

use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::cutscene::{CameraFrame, CameraTrack, SpeechKind, TutorialCamera};
use sf2_game::{dialog_type, EntityClass, EntityId, FowReveal, ObjectSpawn, RevealOrigin};
use sf2_game::{Who, World, DEFAULT_PLAYER, DEFAULT_WORD};

use crate::arg::Arg;
use crate::runtime::ScriptMain;
use crate::world::{Camera, ScriptWorld};

mod ai;
mod building;
mod casts;
mod cutscene;
mod environment;
mod fog;
mod follow;
mod hate;
mod items;
mod kills;
mod kits;
mod lookat;
mod loot;
mod money;
mod party;
mod rts;
mod sight;
mod spellmem;
mod state;
mod team;
mod teleport;
mod tutorial;
pub use casts::TeamCast;
pub use follow::FOLLOW_MODE;
pub use sight::MinimapAlert;
pub use state::GameWorldNotes;

/// The condition classes this adapter answers itself; every other condition is the recording
/// world's `false`.
pub const MODELLED_CONDITIONS: [&str; 46] = [
    "CScriptConditionPlayerFigureCount",
    "CScriptConditionPlayerBuildingCount",
    "CScriptConditionPlayerBuildingExists",
    "CScriptConditionQuestState",
    "CScriptConditionPlayerHasItem",
    "CScriptConditionDialogStarted",
    "CScriptConditionDialogSelected",
    "CScriptConditionDialogStopped",
    "CScriptConditionHasManaHealth",
    "CScriptConditionFigureHasJob",
    "CScriptConditionLeverState",
    "CScriptConditionScriptTagInRectRange",
    "CScriptConditionAnyFigureInCircleRange",
    "CScriptConditionPlayerInCircleRange",
    "CScriptConditionTeamInCircleRange",
    "CScriptConditionPlayerBuildingInCircleRange",
    "CScriptConditionHeroHasItemEquipped",
    "CScriptConditionTutorialAvatarHasItemEquipped",
    "CScriptConditionTutorialAvatarHasSkill",
    "CScriptConditionTutorialAvatarHasMinLevel",
    "CScriptConditionTutorialGetSkillPointsLeft",
    "CScriptConditionScriptTagIsFighting",
    "CScriptConditionPlayerHasGood",
    "CScriptConditionPlayerUnitExists",
    "CScriptConditionUnitInCircleRange",
    "CScriptConditionWorkerHaveJob",
    "CScriptConditionAvatarIsFemale",
    "CScriptConditionTutorialGetBuildHouseMouseToolActive",
    "CScriptConditionTutorialSpellMemorized",
    "CScriptConditionDialogLootIsVisible",
    "CScriptConditionTutorialIsLootDialogVisible",
    "CScriptConditionTutorialStateSet",
    "CScriptConditionTutorialIsTextOnScreen",
    "CScriptConditionTutorialIsTextFinished",
    "CScriptConditionTutorialEquipmentDialogVisible",
    "CScriptConditionTutorialQuestbookDialogVisible",
    "CScriptConditionTutorialInventoryPageSelected",
    "CScriptConditionTutorialFigureSelected",
    "CScriptConditionTutorialUnitAmountSelected",
    "CScriptConditionTutorialGroupContainsUnits",
    "CScriptConditionTutorialGetBuildingTypeSelected",
    "CScriptConditionVisualTimerActive",
    "CScriptConditionTutorialFigureIsFollowing",
    "CScriptConditionIsDaytimeBetween",
    "CScriptConditionPlayerHasMoney",
    "CScriptConditionScriptTagHasHate",
];

/// The action classes this adapter performs itself; every other action is the recording world's
/// no-op.
pub const MODELLED_ACTIONS: [&str; 108] = [
    "CScriptActionSetQuestState",
    "CScriptActionPlayerGiveItem",
    "CScriptActionPlayerTakeItem",
    "CScriptActionPlayerTransferGood",
    "CScriptActionTransferPlayerkit",
    "CScriptActionRequestDialogBegin",
    "CScriptActionDialogRequestEnd",
    "CScriptActionSetDialog",
    "CScriptActionDialogEnable",
    "CScriptActionPlayOneTimeAnim",
    "CScriptActionFigureSetUnswappable",
    "CScriptActionPortalEnable",
    "CScriptActionPortalDisable",
    "CScriptActionPlatformTravelEnable",
    "CScriptActionPlayerSwitchPlatform",
    "CScriptActionPlayerAddTravelStone",
    "CScriptActionFOWDiscover",
    "CScriptActionHealthModify",
    "CScriptActionSpawnNPC",
    "CScriptActionSpawnRTS",
    "CScriptActionPlaceObject",
    "CScriptActionChangeObject",
    "CScriptActionAttack",
    "CScriptActionHoldPosition",
    "CScriptActionFigureLookAt",
    "CScriptActionEntityAbilityAdd",
    "CScriptActionEntityAbilityRemove",
    "CScriptActionCutSceneBegin",
    "CScriptActionCutSceneEnd",
    "CScriptActionCutSceneSay",
    "CScriptActionCutSceneOutCry",
    "CScriptActionSay",
    "CScriptActionLeverEnable",
    "CScriptActionLeverSwitchState",
    "CScriptActionChoice",
    "CScriptActionShowChoices",
    "ScriptActionGiveAvatarXP",
    "CScriptActionPlayerHeroAdd",
    "CScriptActionPlayerHeroRemove",
    "CScriptActionSpawnHero",
    "CScriptActionSpawnAvatar",
    "CScriptActionCommandGoto",
    "CScriptActionFigureTeleport",
    "CScriptActionFigureChangeTeam",
    "CScriptActionFigureHideWeapons",
    "CScriptActionFigureJobTalk",
    "CScriptActionFigureRenderOnly",
    "CScriptActionFigureRenderOnlyUnhide",
    "CScriptActionCombatTurnOffAll",
    "CScriptActionAddCameraTake",
    "CScriptActionCameraTrackBegin",
    "CScriptActionCameraTrackEnd",
    "CScriptActionSetStillCamera",
    "CScriptActionSetCamera",
    "CScriptActionSetCurrentTake",
    "CScriptActionFigureStopJob",
    "CScriptActionFigureChangePlayer",
    "CScriptActionFigureKill",
    "CScriptActionFigureChangeUnit",
    "CScriptActionActivateClan",
    "CScriptActionPlayerAddBuilding",
    "CScriptActionPlayerAddBuildingUpgrade",
    "CScriptActionPlayerGameOver",
    "CScriptActionPlayerVanishRTSUnitsAndBuildingChangeTeam",
    "CScriptActionStartEffect",
    "CScriptActionStopEffect",
    "CScriptActionStartSound",
    "CScriptActionStopStillCamera",
    "CScriptActionEntityLootAdd",
    "CScriptActionEntityLootRemove",
    "CScriptActionFigureLootableDirectly",
    "CScriptActionTutorialSay",
    "CScriptActionTutorialSetSolved",
    "CScriptActionSetTutorialState",
    "CScriptActionResetTutorialState",
    "CScriptActionTutorialSetUIMarker",
    "CScriptActionTutorialResetUIMarker",
    "CScriptActionStartVisualTimer",
    "CScriptActionStopVisualTimer",
    "CScriptActionStopSound",
    "CScriptActionTeleport2StoredPosition",
    "CScriptActionTeamSetCommonSight",
    "CScriptActionMinimapAlert",
    "CScriptActionFigureFollow",
    "CScriptActionKillAllRTSUnits",
    "CScriptActionAtmoZoneChangeType",
    "CScriptActionAiDeActivateClan",
    "CScriptActionAiClearEnemyList",
    "CScriptActionAiAddEnemy",
    "CScriptActionAiRemoveEnemy",
    "CScriptActionAiSetClanParameterAttackFrequency",
    "CScriptActionAiSetClanParameterTroupsize",
    "CScriptActionAiSetClanParameterMilitaryOffensive",
    "CScriptActionAiSetClanParameterConstructionOffensive",
    "CScriptActionAiSetClanParameterLevel",
    "CScriptActionAiSetClanParameterGeneric",
    "CScriptActionAiFullTechtree",
    "CScriptActionAiAddToTechtree",
    "CScriptActionFigureCastSpell",
    "CScriptActionPlayerKillCountInc",
    "CScriptActionPlayerSubMoney",
    "CScriptActionWeatherSet",
    "CScriptActionThirdPersonFigureLookAtDirection",
    "CScriptActionPlayerAddMoney",
    "CScriptActionPlayerChangeTeam",
    "CScriptActionKillBuilding",
    "CScriptActionFOWCover",
    "CScriptActionClearAllHate",
];

/// A `FigureLookAt` request (`SF2-SCRIPT-CMD-FIGURELOOKATDIRECTION`): the adapter keeps it per tag
/// because the world has no facing yet (`SF2-WORLD-JOBS`, open).
#[derive(Debug, Clone, PartialEq)]
pub enum LookAt {
    /// The direction argument, in radians (the parameter layer converted the script's degrees).
    Direction(f32),
    /// The target tag of the entity form; whoever turns the figure resolves it.
    Entity(String),
}

/// One walk order a script gave (`SF2-SCRIPT-CMD-FIGURERUNTOENTITY`): the world receives the
/// `Goto`, and the mode is kept here for the job layer that does not model patrol or force yet.
#[derive(Debug, Clone, PartialEq)]
pub struct WalkOrder {
    /// The figure's tag.
    pub tag: String,
    /// `ktWalkMode*` (1 normal, 2 force, 3 continuous, 4 scout, 5 patrol; `GdsparamsEnums.lua`).
    pub mode: i32,
    /// `ktRunConstant` 1, `ktWalkConstant` 0.
    pub run: bool,
    /// `ktCutsceneWalkOnConstant` 1, off 0.
    pub cutscene: bool,
    /// The destination: a point `[x, z]` or the target's tag.
    pub target: WalkTarget,
}

/// Where a walk order goes.
#[derive(Debug, Clone, PartialEq)]
pub enum WalkTarget {
    /// A point in world units, `[x, z]`.
    Point([f32; 2]),
    /// The tag whose current position the order aimed at.
    Tag(String),
}

/// Where the speech clips are read: the key is install-relative, lower case, with backslashes.
pub type SpeechFiles = Rc<dyn Fn(&str) -> Option<Vec<u8>>>;

/// Where a camera take's `.tak` is read: the same shape as [`SpeechFiles`] (`SF2-CUT-TRACK`).
pub type TakeFiles = Rc<dyn Fn(&str) -> Option<Vec<u8>>>;

/// One `CScriptActionStartEffect` / `-StopEffect` call (`SF2-SCRIPT-CMD-STAGING`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectRequest {
    /// The script tag the effect is attached to.
    pub tag: String,
    /// The effect file; `StopEffect` has none.
    pub file: String,
    /// `EffectStartAtEntityPosition` passed its third word (1): start at the tag's position.
    pub at_position: bool,
    /// `EffectStart` (true) or `EffectStop` (false).
    pub start: bool,
}

/// One `CScriptActionStartSound` or `-StopSound` call (`SF2-SCRIPT-CMD-STAGING`).
#[derive(Debug, Clone, PartialEq)]
pub struct SoundRequest {
    /// The sound file, as the definition completed it.
    pub file: String,
    /// `ktPlaySoundLoopedConstant` (1) or once (0).
    pub looped: bool,
    /// The ambient form's point `[x, y, z]`; `None` for the global forms.
    pub position: Option<[f32; 3]>,
    /// The ambient form's `(MaxRange, FallOffRange)`.
    pub falloff: Option<(f32, f32)>,
    /// Start the sound (`StartSound`) or stop it again (`SoundStop`,
    /// `CScriptActionStopSound`, `src: 0x00A206B0` family).
    pub start: bool,
}

/// One `CScriptActionPlayerGameOver` call (`SF2-SKIRMISH`): the player is out, and the two strings
/// the engine hands its notification (the avatar's tag and the UI text tag).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameOver {
    /// The player the script reported out.
    pub player: String,
    /// `ktDefaultAvatarScriptTagParam`.
    pub avatar: String,
    /// `ktUILocaTagParam`.
    pub text: String,
}

/// What the scripts asked of the picture, kept for a renderer and a camera that do not read it
/// yet (`SF2-SCRIPT-CMD-STAGING`).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Staging {
    /// The tags a cutscene limits drawing to; empty: everything is drawn.
    pub render_only: Vec<String>,
    /// The tags whose weapons are hidden.
    pub weapons_hidden: BTreeSet<String>,
    /// The tags given the cutscene talk job.
    pub talking: BTreeSet<String>,
    /// The camera track (`SF2-CUT-TRACK`): the takes with their durations, one clock, the still
    /// camera and the one-off `CameraTakePlay` take. [`Staging::tick`] samples it.
    pub camera: CameraTrack,
    /// The last `SetCamera` request (`SF2-CUT-TUTORIALCAM`), for the tutorial camera.
    pub tutorial_camera: Option<TutorialCamera>,
    /// The effect starts and stops, in call order.
    pub effects: Vec<EffectRequest>,
    /// The sound starts, in call order.
    pub sounds: Vec<SoundRequest>,
    /// The game-over reports, in call order.
    pub game_over: Vec<GameOver>,
    /// The minimap alert markers, in call order (`CScriptActionMinimapAlert`).
    pub alerts: Vec<MinimapAlert>,
    /// The last `AvatarFollowCameraDirectionUpdate` request: put the third-person camera behind
    /// this tag (`CScriptActionThirdPersonFigureLookAtDirection`).
    pub camera_behind: Option<String>,
    /// The team-form casts the effect pipeline cannot run without a caster entity, in call order
    /// (`CScriptActionFigureCastSpell`, `SF2-SCRIPT-CMD-FIGURECASTSPELL`).
    pub casts: Vec<TeamCast>,
}

impl Staging {
    /// The picture at `now` (seconds of game time, `SF2-WORLD-TICK`): the active take with its
    /// sampled placement (`SF2-CUT-TRACK`, `Take::camera_at`) and the still camera underneath.
    #[must_use]
    pub fn tick(&self, now: f64) -> CameraFrame {
        self.camera.tick(now)
    }
}

/// The world a script main runs against, over one [`World`].
pub struct GameWorld {
    world: World,
    /// The product's layer stack, for the rules that build a figure at run time
    /// (`World::spawn_figure`). A world handed in without it still answers everything else; a
    /// spawn is then counted in [`GameWorld::spawns_skipped`].
    stack: Option<Rc<LayerStack>>,
    /// Calls the world did not model, by `condition <class>` / `action <class>`.
    unmodelled: BTreeMap<String, u64>,
    /// Entities `FigureVanish` removed.
    vanished: usize,
    /// The last `FigureLookAt` per tag.
    look_at: BTreeMap<String, LookAt>,
    /// Walk orders in call order.
    orders: Vec<WalkOrder>,
    /// Tags a script told to hold their position (`CScriptActionHoldPosition`).
    holding: BTreeSet<String>,
    /// Spawns the world could not create because no layer stack was attached.
    spawns_skipped: u64,
    /// What a cutscene asked of the picture (`SF2-SCRIPT-CMD-STAGING`).
    staging: Staging,
    /// The install's files, by lower-case backslash path: the speech clips that time a line.
    /// Not saved; whoever loads the world gives it again.
    speech: Option<SpeechFiles>,
    /// The map's `.tak` files (and the dialog takes), by the script's take name. Not saved; the
    /// take list is (`SF2-SAVE-SCRIPT`), its geometry is re-read from here (`CameraTrack::resolve`).
    take_files: Option<TakeFiles>,
}

impl GameWorld {
    /// Wrap a loaded world. `GameWorld::attach_stack` adds the layer stack that run-time figure
    /// spawns need; without it every other answer still works.
    #[must_use]
    pub fn new(world: World) -> GameWorld {
        GameWorld {
            world,
            stack: None,
            unmodelled: BTreeMap::new(),
            vanished: 0,
            look_at: BTreeMap::new(),
            orders: Vec::new(),
            holding: BTreeSet::new(),
            spawns_skipped: 0,
            staging: Staging::default(),
            speech: None,
            take_files: None,
        }
    }

    /// Wrap a world and the layer stack it was built from, so `SpawnNPC`/`SpawnRTS` build their
    /// figures (`SF2-SCRIPT-CMD-SPAWNNPC`).
    #[must_use]
    pub fn with_stack(world: World, stack: Rc<LayerStack>) -> GameWorld {
        let mut world = GameWorld::new(world);
        world.stack = Some(stack);
        world
    }

    /// Attach the layer stack run-time spawns read their unit records from.
    pub fn attach_stack(&mut self, stack: Rc<LayerStack>) {
        self.stack = Some(stack);
    }

    /// Give the world the install's files so a `CutsceneSay` line lasts as long as its clip
    /// (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`). Without them every line takes the engine's default.
    pub fn set_speech_files(&mut self, files: SpeechFiles) {
        self.speech = Some(files);
    }

    /// Give the world the install's `.tak` files so a take's duration and its sampled camera come
    /// from the file (`SF2-CUT-TAKEDUR`, `SF2-CUT-CAMERA`). Without them a take is still recorded
    /// (its name, tag and target) but has no geometry.
    pub fn set_take_files(&mut self, files: TakeFiles) {
        let loader = Rc::clone(&files);
        self.staging.camera.resolve(&|name| loader(name));
        self.take_files = Some(files);
    }

    /// The picture the camera track shows at `now` (seconds of game time).
    #[must_use]
    pub fn camera_frame(&self, now: f64) -> CameraFrame {
        self.staging.tick(now)
    }

    /// What the cutscenes asked of the picture: for whoever draws it.
    #[must_use]
    pub fn staging(&self) -> &Staging {
        &self.staging
    }

    /// The world, read-only.
    #[must_use]
    pub fn world(&self) -> &World {
        &self.world
    }

    /// The world, for a caller that feeds it commands.
    pub fn world_mut(&mut self) -> &mut World {
        &mut self.world
    }

    /// Give the world back.
    #[must_use]
    pub fn into_world(self) -> World {
        self.world
    }

    /// Calls the world did not model, as `condition <class>` / `action <class>` with counts.
    #[must_use]
    pub fn unmodelled(&self) -> &BTreeMap<String, u64> {
        &self.unmodelled
    }

    /// How many entities `FigureVanish` has taken out of the world.
    #[must_use]
    pub fn vanished(&self) -> usize {
        self.vanished
    }

    /// The last `FigureLookAt` request per tag (`SF2-SCRIPT-CMD-FIGURELOOKATDIRECTION`).
    #[must_use]
    pub fn look_at(&self) -> &BTreeMap<String, LookAt> {
        &self.look_at
    }

    /// Every walk order a script gave, in call order (`SF2-SCRIPT-CMD-FIGURERUNTOENTITY`).
    #[must_use]
    pub fn walk_orders(&self) -> &[WalkOrder] {
        &self.orders
    }

    /// The tags a script told to hold their position.
    #[must_use]
    pub fn holding(&self) -> &BTreeSet<String> {
        &self.holding
    }

    /// Spawns the world could not build because no layer stack was attached.
    #[must_use]
    pub fn spawns_skipped(&self) -> u64 {
        self.spawns_skipped
    }

    /// One 100 ms step of both halves: the script main runs against the world as it stands, then
    /// the world ticks (`end_step`). Returns how many transitions fired. The script clock is the
    /// world's tick (`clock`), so after the pair they agree.
    ///
    /// The line player's skip word (`SF2-CUT-SKIP`) is the last piece of the step: a line that
    /// starts while the scene is being skipped plays no speech and holds nothing, so its finished
    /// word is released at once instead of after the `+0.5 s` tail the timing adds
    /// (`SF2-CUT-SAY`). That is the window class's rule, not the script main's
    /// (`src: 0x00642E10 [decomp]`), and it is what makes a skipped scene fire a line a step.
    pub fn step(&mut self, main: &mut ScriptMain) -> u32 {
        let fired = main.step(self);
        if self.world.cutscenes().skip() && (main.say_left > 0 || main.say_inhibit > 0) {
            main.say_left = 0;
            main.say_inhibit = 0;
            main.say_queue.clear();
        }
        fired
    }

    /// `steps` steps; the total number of transitions fired.
    pub fn run(&mut self, main: &mut ScriptMain, steps: u64) -> u64 {
        let mut fired = 0u64;
        for _ in 0..steps {
            fired += u64::from(self.step(main));
        }
        fired
    }

    fn note(&mut self, kind: &str, class: &str) {
        let key = format!("{kind} {class}");
        *self.unmodelled.entry(key).or_insert(0) += 1;
    }

    /// `PlayerFigureCount` / `PlayerBuildingCount`: `owned >= amount` for a known player
    /// (`SF2-SCRIPT-WORLD-COUNTS`).
    fn count_condition(&self, class: EntityClass, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let amount = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        self.has_known_player(player)
            && count_at_least(self.world.owned_count(player, class), amount)
    }

    /// `QuestState{Player, Quest, State}` (`CScriptConditionQuestState`): the player's book holds
    /// that state, the query word 99 asks whether the quest is known at all
    /// (`SF2-SCRIPT-CMD-QUESTSTATE`). A player the map does not have reads false, as every store
    /// of an unknown player does.
    fn quest_state(&self, args: &[Arg]) -> bool {
        let (Some(player), Some(quest)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return false;
        };
        let state = args.get(2).and_then(Arg::as_int).unwrap_or(0);
        self.has_known_player(player) && self.world.quests().matches(player, quest, state)
    }

    fn has_known_player(&self, player: &str) -> bool {
        let player = resolve_player(player);
        player.is_empty() || self.world.has_player(player)
    }

    /// `PlayerHasGood{Player, Resource, Amount}` (`CScriptConditionPlayerHasGood`,
    /// `src: 0x0098DB10` → `0x00A150E0 [decomp]`): the player's stock of that goods kind is at least
    /// `Amount`. The kind is the resource constant (`ktResourceStoneConstant` 1,
    /// `ktResourceIronConstant` 4 = silver, `ktResourceLenyaConstant` 5).
    fn player_has_good(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let kind = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        let amount = args.get(2).and_then(Arg::as_int).unwrap_or(0).max(0);
        self.has_known_player(player)
            && self.world.inventory().good(player, kind) >= i64::from(amount)
    }

    /// `PlayerHasUnitAmount{Player, UnitId, Amount}` / `PlayerUnitExists` (`CScriptConditionPlayer
    /// UnitExists`, `src: 0x0098D870` → `0x00A171F0 [decomp]`): the player owns at least `Amount`
    /// living units of that id. A player the map does not have reads true in the engine (its walk
    /// finds no player object and answers 1); the world's unknown player has no units and reads
    /// false, as every other store does.
    fn player_unit_exists(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let unit = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        let amount = args.get(2).and_then(Arg::as_int).unwrap_or(1);
        self.has_known_player(player)
            && self
                .world
                .has_unit_amount(player, u32::try_from(unit).unwrap_or(0), amount)
    }

    /// `FigureUnitIsInRange` / `PlayerUnitIsInRange` and their `ToEntity` forms
    /// (`CScriptConditionUnitInCircleRange`, `src: 0x0098DA30` → `0x00A0F830 [decomp]`): a living
    /// figure of that unit type and id stands in the circle. The first string, when present, is
    /// the player form's player; the point form carries `X, Y`, the entity form a target tag.
    fn unit_in_circle(&self, args: &[Arg]) -> bool {
        let (player, first) = match args.first() {
            Some(Arg::Str(name)) => (Some(resolve_player(name)), 1),
            _ => (None, 0),
        };
        let Some(unit_type) = args.get(first).and_then(Arg::as_int) else {
            return false;
        };
        let Some(unit_id) = args.get(first + 1).and_then(Arg::as_int) else {
            return false;
        };
        let range = number(args, first + 2);
        let point = match args.get(first + 3) {
            Some(Arg::Str(tag)) => self.resolve_point(&WalkTarget::Tag(tag.to_string())),
            _ => Some([number(args, first + 3), number(args, first + 4)]),
        };
        let Some(at) = point else {
            return false;
        };
        if let Some(name) = player {
            if !self.has_known_player(name) {
                return false;
            }
        }
        self.world
            .unit_in_circle(unit_type, unit_id, at, range, player)
    }

    /// `TutorialWorkerIsGatheringSilver{Amount}` (`CScriptConditionWorkerHaveJob`,
    /// `src: 0x009FED30` → `0x00A0B1E0 [decomp]`): at least `Amount` workers do the gather job.
    /// The job word is `ktJobGatherSilverConstant` (1, `gdsconditionsstate.lua`); the world's
    /// gathering task towards a silver deposit is the stand-in for that job.
    fn worker_have_job(&self, args: &[Arg]) -> bool {
        let amount = args.first().and_then(Arg::as_int).unwrap_or(0);
        let job = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        if job != 1 {
            return false;
        }
        count_at_least(
            self.world.workers_gathering(sf2_game::goods::SILVER),
            amount,
        )
    }

    /// `AvatarIsFemale{Player}` (`CScriptConditionAvatarIsFemale`, `src: 0x009FECC0` →
    /// `0x00A0B1A0 [decomp]`): the player's avatar carries the figure sex bit. The world keeps the
    /// word in its script flags; nothing fills it yet (the avatar-creation/save lane does), so an
    /// untouched player reads male — the engine's 0.
    fn avatar_is_female(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        self.has_known_player(player) && self.world.script_flags().avatar_female(player)
    }

    /// `BuildingIsAboutToBeBuilt{BuildingId}` (`CScriptConditionTutorialGetBuildHouseMouseTool
    /// Active`, `src: 0x009FF040` → `0x00A0A980 [decomp]`): the place-building tool is armed for
    /// that id. The world has no mouse; a construction site of the local player with that id is the
    /// stand-in (`World::pending_building`).
    fn building_about_to_be_built(&self, args: &[Arg]) -> bool {
        let id = args.first().and_then(Arg::as_int).unwrap_or(0);
        self.world.pending_building(DEFAULT_PLAYER, id)
    }

    /// `CScriptActionSetQuestState{Player, Quest, State, Override}`
    /// (`SF2-SCRIPT-CMD-QUESTSTATE`).
    fn set_quest_state(&mut self, args: &[Arg]) {
        let (Some(player), Some(quest)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return;
        };
        let state = args.get(2).and_then(Arg::as_int).unwrap_or(0);
        let reactivate = args.get(3).and_then(Arg::as_int).unwrap_or(0) != 0;
        if self.has_known_player(player) {
            self.world
                .quests_mut()
                .set(player, quest, state, reactivate);
        }
    }

    /// `FigureSetUnswappable{Tag, Value}`: `FigureSwappingDisable` passes 1, `FigureSwappingEnable`
    /// 0 (`SF2-SCRIPT-CMD-FIGURESETUNSWAPPABLE`).
    fn set_unswappable(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let value = args.get(1).and_then(Arg::as_int).unwrap_or(1);
        self.world.script_flags_mut().set_swappable(tag, value);
    }

    /// `FOWDiscover{FogOfWarId, ...}` in both constructors: the `AtEntity` form names a tag after
    /// the id, the point form three coordinates (`SF2-SCRIPT-CMD-FOWDISCOVER`).
    fn fow_discover(&mut self, args: &[Arg]) {
        let Some(fog) = args.first().and_then(Arg::as_int) else {
            return;
        };
        let Some(second) = args.get(1) else {
            return;
        };
        let reveal = if let Some(tag) = second.as_str() {
            FowReveal {
                fog,
                origin: RevealOrigin::Tag,
                tag: tag.to_string(),
                range: number(args, 2),
                height: number(args, 3),
                flag: args.get(4).and_then(Arg::as_int).unwrap_or(0),
            }
        } else {
            let (x, y) = (number(args, 1), number(args, 2));
            FowReveal {
                fog,
                origin: RevealOrigin::Point(x, y),
                tag: String::new(),
                range: number(args, 3),
                height: number(args, 4),
                flag: args.get(5).and_then(Arg::as_int).unwrap_or(0),
            }
        };
        self.world.script_flags_mut().add_reveal(reveal);
    }

    // ---------------------------------------------------------------- health, jobs, levers

    /// `FigureHasHealth` / `FigureHasMana` / `BuildingHasHealth{Tag, Percent, Kind}`
    /// (`CScriptConditionHasManaHealth`, `src: 0x00A125A0 [decomp]`): the condition walks every
    /// entity carrying the tag and is true when **any** of them has at least `Percent` of its
    /// pool — `round(current x 100 / max + 0.5) >= Percent`, with `max` 0 reading as 0 percent.
    /// Kind 0 asks health, 1 mana; a building answers health only (the engine's class-2 branch
    /// tests kind 0 and skips everything else). The world has a pool for figures only: a
    /// building carries no stats yet, so the building form reads false (**open**).
    fn has_mana_health(&self, args: &[Arg]) -> bool {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        let percent = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        let kind = args.get(2).and_then(Arg::as_int).unwrap_or(0);
        self.world.living_tagged(tag).any(|entity| {
            if entity.class != EntityClass::Figure {
                return false;
            }
            let Some(stats) = &entity.stats else {
                return false;
            };
            let (current, max) = match kind {
                0 => (stats.health, stats.health_aspect.max()),
                1 => (stats.mana, stats.mana_aspect.max()),
                _ => return false,
            };
            pool_percent(current, max) >= i64::from(percent)
        })
    }

    /// `FigureIsIdle` / `FigureHasJob{Tag, JobId}` (`CScriptConditionFigureHasJob`,
    /// `src: 0x00A0AB80 [decomp]`): true when at least one living figure carries the tag and
    /// **every** one of them runs that job. The condition's `0` is "idle" and the engine accepts
    /// job ids 0 and 1 there — the world's machine has no job for a figure it never touched, and
    /// [`sf2_game::JobKind::Idle`] is id 1. The `1` form asks for job 3 **and** a second word 4, a
    /// job the world does not model, and any other id answers false.
    fn figure_has_job(&self, args: &[Arg]) -> bool {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        let wanted = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        let mut figures = self
            .world
            .living_tagged(tag)
            .filter(|entity| entity.class == EntityClass::Figure)
            .peekable();
        figures.peek().is_some()
            && wanted == 0
            && figures.all(|entity| {
                self.world
                    .running_job(entity.id)
                    .is_none_or(|job| job.id() <= 1)
            })
    }

    /// `FigureIsInCombat{Tag}` (`CScriptConditionScriptTagIsFighting`,
    /// `src: 0x00A0AD00 [decomp]`): any living figure carrying the tag is fighting
    /// (`SF2-SCRIPT-CMD-FIGUREISFIGHTING`).
    fn is_fighting(&self, args: &[Arg]) -> bool {
        args.first().and_then(Arg::as_str).is_some_and(|tag| {
            self.world.living_tagged(tag).any(|entity| {
                entity.class == EntityClass::Figure && self.world.is_fighting(entity.id)
            })
        })
    }

    /// `LeverIsOn` / `GateIsOpen{Tag, State}` (`CScriptConditionLeverState`,
    /// `src: 0x00A127E0 [decomp]`): the lever's **state word** equals the argument. A lever no
    /// script touched has no word, which reads false.
    fn lever_state(&self, args: &[Arg]) -> bool {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        let state = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        self.world.levers().state(tag) == Some(state)
    }

    // ---------------------------------------------------------------- ranges

    /// `FigureIsInRect` / `BuildingIsInRect{Tag, A, B, C, D}` (`CScriptConditionScriptTagInRectRange`,
    /// `src: 0x00A0F2D0 [decomp]`): the constructor normalises the two opposite corners
    /// (`src: 0x00A10650 [decomp]`: `Left = min(a, c)`, `Top = min(b, d)`, `Right = max(a, c)`,
    /// `Bottom = max(b, d)`), and the evaluate is true when a living entity carrying the tag
    /// stands in `Left <= x <= Right` and `Top <= y <= Bottom`: all four edges are inside. The shipped definition's parameter
    /// names (`ktTopParam, ktLeftParam, ktBottomParam, ktRightParam`) are rotated against those
    /// fields; the trace's values (`'WORKER5', 103, 161, 123, 155`) only make sense as two
    /// corners. The engine tests figures and buildings for life and objects not at all; the
    /// world's `alive` flag covers all three.
    fn in_rect(&self, args: &[Arg]) -> bool {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        let (a, b, c, d) = (
            number(args, 1),
            number(args, 2),
            number(args, 3),
            number(args, 4),
        );
        let (left, right) = (a.min(c), a.max(c));
        let (top, bottom) = (b.min(d), b.max(d));
        self.world.living_tagged(tag).any(|entity| {
            let (x, y) = (entity.position[0], entity.position[2]);
            left <= x && x <= right && top <= y && y <= bottom
        })
    }

    /// `AnyFigureIsInRange{Range, X, Y}` (`CScriptConditionAnyFigureInCircleRange`,
    /// `src: 0x00A0EF70 [decomp]`): the engine's circle query over figures (kind 2) around the
    /// point is non-empty. The shipped definition is commented out, so no campaign uses it.
    fn any_figure_in_circle(&self, args: &[Arg]) -> bool {
        let range = number(args, 0);
        let at = [number(args, 1), number(args, 2)];
        self.entities_in_circle(EntityClass::Figure, at, range)
            .next()
            .is_some()
    }

    /// `PlayerFigureIsInRange{Player, Range, X, Y | TargetTag, Flag}`
    /// (`CScriptConditionPlayerInCircleRange`, `src: 0x00A0F6C0 [decomp]`): a living figure of
    /// that player stands in the circle. The flag is `ktIncludeAvatarConstant` 0 or
    /// `ktExcludeAvatarConstant` 1 (`GdsparamsMisc.lua`): with 1 the engine skips the avatar
    /// (the figure's class word `+0xdc` is 3); the world knows the avatar as category 4.
    fn player_in_circle(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        if !self.has_known_player(player) {
            return false;
        }
        let Some((range, at, flag)) = circle_target(self, args, 1) else {
            return false;
        };
        self.entities_in_circle(EntityClass::Figure, at, range)
            .any(|entity| {
                entity.owner.as_deref() == Some(player) && (flag == 0 || !is_avatar(entity))
            })
    }

    /// `FigureTeamIsInRange{Team, Range, X, Y | TargetTag, Flag}`
    /// (`CScriptConditionTeamInCircleRange`, `src: 0x00A0F570 [decomp]`): a living figure whose
    /// **team byte** is the named team's (`0x007DB9E0` resolves the name to that byte) stands in
    /// the circle; the avatar flag is the player form's.
    fn team_in_circle(&self, args: &[Arg]) -> bool {
        let Some(team) = args.first().and_then(Arg::as_str) else {
            return false;
        };
        let Some(kind) = self
            .world
            .teams()
            .iter()
            .find(|entry| entry.name == team)
            .map(|entry| entry.kind)
        else {
            return false;
        };
        let Some((range, at, flag)) = circle_target(self, args, 1) else {
            return false;
        };
        self.entities_in_circle(EntityClass::Figure, at, range)
            .any(|entity| entity.team == Some(kind) && (flag == 0 || !is_avatar(entity)))
    }

    /// `PlayerBuildingIsInRange{Player, UnitType, BuildingId, Range, X, Y | TargetTag}`
    /// (`CScriptConditionPlayerBuildingInCircleRange`, `src: 0x00A0F980 [decomp]`): the **first**
    /// living building in the circle with that player and id (id 0 matches any) decides: with
    /// `UnitType` 2 (RTS) the answer is whether the map marks it `rts`, with every other word
    /// whether it does not. The engine's order of the circle query was not read; the world's is
    /// the load order.
    fn player_building_in_circle(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        if !self.has_known_player(player) {
            return false;
        }
        let unit_type = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        let building = args.get(2).and_then(Arg::as_int).unwrap_or(0);
        let Some((range, at, _)) = circle_target(self, args, 3) else {
            return false;
        };
        self.entities_in_circle(EntityClass::Building, at, range)
            .find(|entity| {
                entity.owner.as_deref() == Some(player)
                    && (building == 0 || i64::from(entity.kind) == i64::from(building))
            })
            .is_some_and(|entity| entity.rts == (unit_type == RTS_UNIT_TYPE))
    }

    /// Every living entity of `class` within `range` of `at`, height ignored — the engine's
    /// circle query (`0x008272E0`: point, range, kind), whose "inside" is `d <= range` as
    /// the tag range condition states (`SF2-SCRIPT-CMD-FIGUREISINRANGETOENTITY`).
    fn entities_in_circle(
        &self,
        class: EntityClass,
        at: [f32; 2],
        range: f32,
    ) -> impl Iterator<Item = &sf2_game::Entity> {
        self.world.entities().iter().filter(move |entity| {
            entity.alive
                && entity.class == class
                && (entity.position[0] - at[0]).hypot(entity.position[2] - at[1]) <= range
        })
    }

    // ---------------------------------------------------------------- health, XP

    /// `FigureHealthSet/Add/Subtract`, `FigureManaSet/Add/Subtract`, `BuildingHealth*{Tag,
    /// Operator, Percent, Kind}` (`CScriptActionHealthModify`, the engine class
    /// `CScriptActionHealthManaModify`, `src: 0x00A1FE70` and `0x00A1C510 [decomp]`) on the
    /// **one** entity the tag means (`SF2-SCRIPT-WORLD-ONE`): the amount is `Percent x max x
    /// 0.01` of the pool, the percentage read as unsigned, and the operator assigns it (no
    /// clamp), adds it or subtracts it through the pool's change function —
    /// `kiHealthModifyAssign` 0, `Add` 1, `Subtract` 2 (`GdsparamsEnums.lua`). Kind 0 is health,
    /// 1 mana.
    fn health_modify(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let operator = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        // The engine converts the word as unsigned: a negative number reads as a huge one.
        let percent = args.get(2).and_then(Arg::as_int).unwrap_or(0) as u32 as f32;
        let kind = args.get(3).and_then(Arg::as_int).unwrap_or(0);
        if !matches!(kind, 0 | 1) {
            return;
        }
        let Some(id) = self.world.first_tagged(tag) else {
            return;
        };
        let Some(stats) = self
            .world
            .entity(id)
            .filter(|e| e.class == EntityClass::Figure)
            .and_then(|e| e.stats.as_ref())
        else {
            return;
        };
        let max = if kind == 0 {
            stats.health_aspect.max()
        } else {
            stats.mana_aspect.max()
        };
        let amount = percent * max * 0.01;
        let delta = match operator {
            0 => {
                self.world.assign_pool(id, kind == 1, amount);
                return;
            }
            1 => amount,
            2 => -amount,
            _ => return,
        };
        if kind == 0 {
            self.world.change_health(id, delta);
        } else if let Some(stats) = self
            .world
            .entity_mut(id)
            .and_then(|entity| entity.stats.as_mut())
        {
            stats.change_mana(delta);
        }
    }

    /// `AvatarXPGive{Player, Amount}` (`ScriptActionGiveAvatarXP`, engine
    /// `CScriptActionGiveAvatarXP`, `src: 0x00A1C590` → `0x008632A0 [decomp]`): the amount goes to
    /// that player's avatar and the level-up loop runs (`SF2-RULES-A-XPTABLE`,
    /// [`World::add_avatar_xp`]). An unknown player gives nothing.
    fn give_avatar_xp(&mut self, args: &[Arg]) {
        let (Some(player), Some(amount)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        if amount > 0 {
            self.world
                .add_avatar_xp(resolve_player(player), u32::try_from(amount).unwrap_or(0));
        }
    }

    // ---------------------------------------------------------------- heroes and the avatar

    /// `PlayerHeroAdd{Player, HeroId}` (`CScriptActionPlayerHeroAdd`, `src: 0x00A20980`,
    /// `0x00863C10 [decomp]`): the roster entry of hero record `HeroId`, no figure
    /// (`SF2-SCRIPT-CMD-HEROES`).
    fn hero_add(&mut self, args: &[Arg]) {
        let (Some(player), Some(record)) = (
            args.first().and_then(Arg::as_str).map(resolve_player),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        let Some(stack) = self.stack.as_ref().map(Rc::clone) else {
            self.spawns_skipped += 1;
            return;
        };
        let record = u32::try_from(record).unwrap_or(0);
        let _ = self.world.add_hero(&stack, player, record);
    }

    /// `PlayerHeroRemove{Player, Tag}` (`CScriptActionPlayerHeroRemove`, `src: 0x00A20BD0`,
    /// `0x00863C70 [decomp]`): the hero of that name leaves the roster and the world.
    fn hero_remove(&mut self, args: &[Arg]) {
        if let Some((player, name)) = pair(args) {
            self.world.remove_hero(resolve_player(player), name);
        }
    }

    /// `FigureHeroSpawn{Player, Tag, X, Y, Direction}` and `FigureHeroSpawnToEntity{Player, Tag,
    /// TargetTag, Direction}` (`CScriptActionSpawnHero`, `src: 0x00A218B0`, `0x00863700
    /// [decomp]`): `Tag` names a hero of the roster; a hero that is not there spawns nothing. The
    /// direction is kept as a look-at request (the world has no facing).
    fn spawn_hero(&mut self, args: &[Arg]) {
        let Some((player, name)) = pair(args) else {
            return;
        };
        let player = resolve_player(player);
        let (target, direction) = match args.get(2) {
            Some(Arg::Str(tag)) => (WalkTarget::Tag(tag.to_string()), number(args, 3)),
            _ => (
                WalkTarget::Point([number(args, 2), number(args, 3)]),
                number(args, 4),
            ),
        };
        let Some(stack) = self.stack.as_ref().map(Rc::clone) else {
            self.spawns_skipped += 1;
            return;
        };
        let Some(at) = self.resolve_point(&target) else {
            return;
        };
        if let Ok(id) = self.world.spawn_hero(&stack, player, name, at) {
            if let Some(tag) = self.world.entity(id).and_then(|e| e.tag.clone()) {
                self.look_at.insert(tag, LookAt::Direction(direction));
            }
        }
    }

    /// `AvatarHasSkill{Player, Skill}`.
    fn avatar_has_skill(&self, args: &[Arg]) -> bool {
        self.avatar_sheet(args)
            .is_some_and(|(sheet, id)| sheet.learned.contains(&id))
    }

    /// The avatar sheet of the first argument and the second argument as an id.
    fn avatar_sheet(&self, args: &[Arg]) -> Option<(&sf2_game::Sheet, u32)> {
        let player = resolve_player(args.first().and_then(Arg::as_str)?);
        let id = u32::try_from(args.get(1).and_then(Arg::as_int)?).ok()?;
        Some((self.world.sheet(player, Who::Avatar)?, id))
    }

    /// `AvatarHasMinLevel{Player, Level}`.
    fn avatar_has_level(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let level = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        self.world
            .avatar_xp(player)
            .is_some_and(|avatar| i64::from(avatar.level) >= i64::from(level))
    }

    /// `HeroHasSkillPointsLeft{Player, Hero, Value}`: `Hero` is 0 for the avatar and 1..5 for a
    /// party position (`[data gdsparamsmisc.lua ktHeroParam]`); the value is the true constant, and
    /// the negated command wraps the condition in a NOT.
    fn skill_points_left(&self, args: &[Arg]) -> bool {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return false;
        };
        let who = match args.get(1).and_then(Arg::as_int).unwrap_or(0) {
            0 => Who::Avatar,
            n => match u8::try_from(n - 1) {
                Ok(at) => Who::Hero(at),
                Err(_) => return false,
            },
        };
        let wanted = args.get(2).and_then(Arg::as_int).unwrap_or(1) != 0;
        self.world
            .skill_points(player, who)
            .is_some_and(|points| (points > 0) == wanted)
    }

    // ---------------------------------------------------------------- figures and objects

    /// `SpawnNPC` / `SpawnRTS` and the `ToEntity` / kit forms (`SF2-SCRIPT-CMD-SPAWNNPC`).
    /// Every form builds one figure from a unit id, a level (at least 1), a script tag and a
    /// position — either two coordinates or the position of a target tag at execute time — owned
    /// by a player (RTS forms, the kit forms through the player the kit belongs to) or by the
    /// player the given team links (NPC forms, `SF2-WORLD-OWNERS`).
    fn spawn_figure(&mut self, class: &str, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let Some(form) = SpawnForm::of(class, args) else {
            self.note("action", class);
            return;
        };
        let Some(stack) = self.stack.as_ref().map(Rc::clone) else {
            self.spawns_skipped += 1;
            return;
        };
        let Some(at) = self.resolve_point(&form.target) else {
            return;
        };
        let unit = sf2_game::UnitRef {
            id: form.unit,
            category: form.category,
        };
        // `FigureRtsKitSpawn` puts the unit into a kit that nobody owns yet; the later transfer
        // gives it the player (`SF2-RTS-KITTRANSFER`).
        let into_kit = match &form.owner {
            Some((SpawnOwner::Kit, name)) => Some(name.clone()),
            _ => None,
        };
        let owner = if into_kit.is_some() {
            None
        } else {
            self.spawn_owner(&form.owner)
        };
        let level = form
            .relative_to
            .as_ref()
            .map_or(form.level, |(player, add)| {
                self.avatar_relative(player, *add)
            });
        let spawn = sf2_game::Spawn {
            unit,
            level,
            tag: Some(tag),
            owner: owner.as_deref(),
            at,
        };
        match self.world.spawn_figure(&stack, spawn) {
            Some(id) => {
                if let Some(kit) = into_kit {
                    self.spawn_into_kit(&kit, id);
                }
            }
            None => self.note("action", class),
        }
    }

    /// The `LRTA` level (`src: 0x00A34790 [decomp]`): the level word added to the level of that
    /// player's avatar, at least 1; 1 for a player the map does not have.
    fn avatar_relative(&self, player: &str, add: i32) -> u16 {
        let player = resolve_player(player);
        if !self.world.has_player(player) {
            return 1;
        }
        let avatar = self.world.avatar_xp(player).map_or(1, |a| a.level);
        u16::try_from(i32::from(avatar).saturating_add(add).max(1)).unwrap_or(u16::MAX)
    }

    /// The player a spawn's owner word means: a name the RTS forms pass or the player a team links
    /// (`SF2-WORLD-OWNERS`). A kit (`FigureRtsKitSpawn`) has **no** player yet - the unit is
    /// spawned into the kit and handed over by the following transfer (`SF2-RTS-KITTRANSFER`), so
    /// its owner stays empty. A team that links nobody gives no owner.
    fn spawn_owner(&self, owner: &Option<(SpawnOwner, String)>) -> Option<String> {
        let (kind, name) = owner.as_ref()?;
        match kind {
            SpawnOwner::Player => Some(name.clone()),
            SpawnOwner::Team => self
                .world
                .teams()
                .iter()
                .find(|team| team.name == *name)
                .and_then(|team| self.world.team_player(team.kind))
                .map(str::to_owned),
            SpawnOwner::Kit => None,
        }
    }

    /// `FigureRespawn{X, Y}` / `FigureRespawnToEntity{TargetTag}`: the tag's own record supplies
    /// unit and level (`src: 0x00A345B0 [decomp]`), the point the position.
    fn respawn(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let Some(stack) = self.stack.as_ref().map(Rc::clone) else {
            self.spawns_skipped += 1;
            return;
        };
        let target = match args.get(1) {
            Some(Arg::Str(reference)) => WalkTarget::Tag(reference.to_string()),
            _ => WalkTarget::Point([number(args, 1), number(args, 2)]),
        };
        let Some(at) = self.resolve_point(&target) else {
            return;
        };
        self.world.respawn_tagged(&stack, tag, at);
    }

    /// The spawn classes' one rule, reachable both through [`ScriptWorld::spawn`] (the runtime's
    /// typed hook) and through [`ScriptWorld::action`] (a caller that hands the class by name).
    fn spawn_class(&mut self, class: &str, args: &[Arg]) {
        match (class, args.len()) {
            ("CScriptActionSpawnNPC", 2 | 3) => self.respawn(args),
            ("CScriptActionSpawnNPC" | "CScriptActionSpawnRTS", _) => {
                self.spawn_figure(class, args);
            }
            _ => self.action(class, args),
        }
    }

    /// `FigureRunToEntity` / `FigureWalk` / `FigurePatrolWalk` and the rest of the family
    /// (`CScriptActionCommandGoto`, `SF2-SCRIPT-CMD-FIGURERUNTOENTITY`): the constructor is `(Tag,
    /// WalkMode, WalkOrRun, X, Y, CutsceneWalk)` for the point form (`0x00CFA1E0 [rtti]`) and
    /// `(Tag, TargetTag, WalkMode, WalkOrRun, CutsceneWalk)` for the entity form
    /// (`0x00CFA2C8 [rtti]`); the runtime appends the action's own point list after the
    /// constructor arguments. The world receives a `Command::Goto` to the point or to the target's
    /// position at execute time, and the order is kept with its mode (no patrol or force walk in
    /// the job layer yet, `SF2-WORLD-JOBS` open).
    fn figure_goto(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let (mode, run, cutscene, target) = match args.get(1) {
            Some(Arg::Str(target)) => (
                args.get(2).and_then(Arg::as_int).unwrap_or(1),
                args.get(3).and_then(Arg::as_int).unwrap_or(0) != 0,
                args.get(4).and_then(Arg::as_int).unwrap_or(0) != 0,
                WalkTarget::Tag(target.to_string()),
            ),
            _ => (
                args.get(1).and_then(Arg::as_int).unwrap_or(1),
                args.get(2).and_then(Arg::as_int).unwrap_or(0) != 0,
                args.get(5).and_then(Arg::as_int).unwrap_or(0) != 0,
                WalkTarget::Point([number(args, 3), number(args, 4)]),
            ),
        };
        self.orders.push(WalkOrder {
            tag: tag.to_string(),
            mode,
            run,
            cutscene,
            target: target.clone(),
        });
        let Some(at) = self.resolve_point(&target) else {
            return;
        };
        let ids: Vec<EntityId> = self
            .world
            .living_tagged(tag)
            .filter(|entity| entity.class == EntityClass::Figure)
            .map(|entity| entity.id)
            .collect();
        for entity in ids {
            self.world
                .push_command(sf2_game::Command::Goto { entity, target: at });
        }
    }

    /// Where a walk order or a spawn target points: the tag's first living position, or the point
    /// itself when it is finite (`SF2-SCRIPT-WORLD-POSITION`).
    fn resolve_point(&self, target: &WalkTarget) -> Option<[f32; 2]> {
        match target {
            WalkTarget::Point(at) if at[0].is_finite() && at[1].is_finite() => Some(*at),
            WalkTarget::Point(_) => None,
            WalkTarget::Tag(tag) => self
                .world
                .living_tagged(tag)
                .next()
                .map(|entity| [entity.position[0], entity.position[2]]),
        }
    }

    /// `ObjectSpawn{ObjectId, X, Y, Direction, Tag}` in both constructors
    /// (`CScriptActionPlaceObject`, `src: 0x00A217E0` → `0x008637F0 [decomp]`): the object is
    /// placed whether or not the tag is empty; the `ToEntity` form takes the target's position at
    /// execute time.
    fn place_object(&mut self, args: &[Arg]) {
        let Some(kind) = args.first().and_then(Arg::as_int) else {
            return;
        };
        let (at, direction, tag) = match args.get(1) {
            Some(Arg::Str(target)) => {
                let Some(at) = self.resolve_point(&WalkTarget::Tag(target.to_string())) else {
                    return;
                };
                (at, number(args, 2), args.get(3).and_then(Arg::as_str))
            }
            _ => (
                [number(args, 1), number(args, 2)],
                number(args, 3),
                args.get(4).and_then(Arg::as_str),
            ),
        };
        self.world.spawn_object(ObjectSpawn {
            kind: u32::try_from(kind).unwrap_or(0),
            tag,
            at,
            direction,
        });
    }

    /// `ObjectChange{Tag, ObjectId, X, Y, Direction}` / `ObjectVanish{Tag}`
    /// (`CScriptActionChangeObject`, `src: 0x00A205B0` → `0x008627E0 [decomp]`): on the one
    /// entity the tag means, object id 0 removes the object, its own id turns it, another id
    /// replaces it at the position.
    fn change_object(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let kind = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        self.world.change_object(
            tag,
            u32::try_from(kind).unwrap_or(0),
            [number(args, 2), number(args, 3)],
            number(args, 4),
        );
    }

    /// `FigureAttackEntity{Tag, TargetTag, ?}` (`CScriptActionAttack`, `src: 0x00A20B20` →
    /// `0x00862370 [decomp]`): every living figure carrying the attacker tag is ordered onto the
    /// first living figure carrying the target tag (`Command::Attack`, `SF2-WORLD-JOBS`: the
    /// chain ends after one blow and a caller that wants an auto-attack orders again).
    fn attack(&mut self, args: &[Arg]) {
        let (Some(tag), Some(target)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_str),
        ) else {
            return;
        };
        let Some(victim) = self.world.living_tagged(target).next().map(|e| e.id) else {
            return;
        };
        let attackers: Vec<EntityId> = self
            .world
            .living_tagged(tag)
            .filter(|entity| entity.class == EntityClass::Figure)
            .map(|entity| entity.id)
            .collect();
        for entity in attackers {
            self.world.push_command(sf2_game::Command::Attack {
                entity,
                target: victim,
            });
        }
    }

    /// `FigureHoldPosition{Tag}` (`CScriptActionHoldPosition`, `src: 0x00A20580` →
    /// `0x00862F80 [decomp]`, which sets the figure's hold flag): the world stops the figure and
    /// the tag is kept as holding, so a later job layer keeps it in place.
    fn hold_position(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.holding.insert(tag.to_string());
        let ids: Vec<EntityId> = self
            .world
            .living_tagged(tag)
            .filter(|entity| entity.class == EntityClass::Figure)
            .map(|entity| entity.id)
            .collect();
        for entity in ids {
            self.world.push_command(sf2_game::Command::Stop { entity });
        }
    }

    /// `FigureLookAtDirection{Tag, Direction}` / `FigureLookAtEntity{Tag, TargetTag}`
    /// (`CScriptActionFigureLookAt`, `src: 0x00A20520 [decomp]`): the request is kept per tag —
    /// the world keeps no facing yet (`SF2-WORLD-JOBS`, open), so nothing is turned.
    fn figure_look_at(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let request = match args.get(1) {
            Some(Arg::Str(target)) => LookAt::Entity(target.to_string()),
            _ => LookAt::Direction(number(args, 1)),
        };
        self.look_at.insert(tag.to_string(), request);
    }

    /// `FigureTeleport{Tag, X, Y}` / `FigureTeleportToEntity{Tag, TargetTag}`
    /// (`CScriptActionFigureTeleport`, `src: 0x00A35660` → `0x008630D0 [decomp]`): every living
    /// figure carrying the tag is put at the point, its orders dropped
    /// (`SF2-SCRIPT-CMD-FIGURETELEPORT`).
    fn teleport(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let target = match args.get(1) {
            Some(Arg::Str(reference)) => WalkTarget::Tag(reference.to_string()),
            _ => WalkTarget::Point([number(args, 1), number(args, 2)]),
        };
        let Some(at) = self.resolve_point(&target) else {
            return;
        };
        // The engine records where the tag's figure stood before moving it
        // (`SF2-WORLD-TELEPORTBACK`), so `CutsceneFigureTeleportBack` can bring it back.
        self.remember_position(tag);
        for id in self.living_figures(tag) {
            self.world.teleport(id, at);
        }
    }

    /// `FigureTeamTransfer{Tag, Team}` (`CScriptActionFigureChangeTeam`, `src: 0x00A20600` →
    /// `0x00862C90 [decomp]`): every figure carrying the tag joins the named team; an unknown
    /// team or the team byte 0 changes nothing (`SF2-SCRIPT-CMD-FIGURETEAMTRANSFER`).
    fn change_team(&mut self, args: &[Arg]) {
        let Some((tag, team)) = pair(args) else {
            return;
        };
        let Some(kind) = self
            .world
            .teams()
            .iter()
            .find(|entry| entry.name == team)
            .map(|entry| entry.kind)
            .filter(|kind| *kind != 0)
        else {
            return;
        };
        for id in self.living_figures(tag) {
            self.world.set_team(id, kind);
        }
    }

    /// `FigureStop{Tag}` (`CScriptActionFigureStopJob`, `src: 0x00A205D0` → `0x00863000
    /// [decomp]`): every figure carrying the tag drops its job for an idle one; the cutscene
    /// talk job ends with it.
    fn stop_job(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.staging.talking.remove(tag);
        for entity in self.living_figures(tag) {
            self.world.push_command(sf2_game::Command::Stop { entity });
        }
    }

    /// `FigurePlayerTransfer{Tag, Player}` (`CScriptActionFigureChangePlayer`,
    /// `src: 0x00A205E0` → `0x00862EB0 [decomp]`): every living figure carrying the tag is
    /// given to a player the map has (`SF2-SCRIPT-CMD-FIGUREPLAYERTRANSFER`).
    fn change_player(&mut self, args: &[Arg]) {
        let Some((tag, player)) = pair(args) else {
            return;
        };
        let player = resolve_player(player);
        if !self.world.has_player(player) {
            return;
        }
        for id in self.living_figures(tag) {
            self.world.set_player(id, player);
        }
    }

    /// `CutsceneFigureWeaponsHide/Show{Tag}` (`CScriptActionFigureHideWeapons`,
    /// `src: 0x00A20E20 [decomp]`).
    fn hide_weapons(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        if args.get(1).and_then(Arg::as_int).unwrap_or(1) != 0 {
            self.staging.weapons_hidden.insert(tag.to_string());
        } else {
            self.staging.weapons_hidden.remove(tag);
        }
    }

    /// `FigureCutsceneTalkJobSet{Tag}` (`CScriptActionFigureJobTalk`, `src: 0x00A20B40` →
    /// `0x008632D0 [decomp]`): each living figure with the tag drops its job for the talk job,
    /// which the world does not model: it stops and is kept as talking.
    fn job_talk(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.staging.talking.insert(tag.to_string());
        for entity in self.living_figures(tag) {
            self.world.push_command(sf2_game::Command::Stop { entity });
        }
    }

    /// `CutsceneFigureRenderList{Tag}` with its `Add` calls (`CScriptActionFigureRenderOnly`,
    /// `src: 0x00A20F10 [decomp]`): only these tags are to be drawn until
    /// `CutsceneFigureRenderAll`.
    fn render_only(&mut self, args: &[Arg]) {
        self.staging.render_only = args
            .iter()
            .filter_map(Arg::as_str)
            .map(str::to_string)
            .collect();
    }

    // `CameraTakeAddToTrack{File, Tag, TargetTag}` (`CScriptActionAddCameraTake`) and the rest of
    // the camera track are in `game_world/cutscene.rs` (`SF2-CUT-TRACK`).

    fn living_figures(&self, tag: &str) -> Vec<EntityId> {
        self.world
            .living_tagged(tag)
            .filter(|entity| entity.class == EntityClass::Figure)
            .map(|entity| entity.id)
            .collect()
    }

    // ---------------------------------------------------------------- cutscenes and UI state

    /// `CScriptActionCutSceneBegin{MusicFile}`: start a cutscene (`SF2-SCRIPT-CMD-CUTSCENEBEGIN`).
    fn cutscene_begin(&mut self, args: &[Arg]) {
        let music = args.first().and_then(Arg::as_str).unwrap_or_default();
        self.world.cutscenes_mut().begin(music);
    }

    /// `CScriptActionCutSceneEnd`: end the running cutscene.
    fn cutscene_end(&mut self) {
        self.world.cutscenes_mut().end();
    }

    /// `FigureOutcry{TextTag, Tag}` and its immediate/alert forms (`CScriptActionCutSceneOutCry`,
    /// `src: 0x00A204F0 [decomp]`): a line with its text tag, speaker and the text the outcry
    /// system resolved, kept in call order for the UI that will show it.
    fn cutscene_outcry(&mut self, args: &[Arg]) {
        let text = args.get(2).and_then(Arg::as_str).unwrap_or_default();
        let tail = args.get(3).and_then(Arg::as_int).unwrap_or(0);
        self.world.cutscenes_mut().say(
            SpeechKind::OutCry,
            text_or(args, 0),
            text_or(args, 1),
            text,
            tail,
        );
    }

    /// `CScriptActionSay(tag, textTag, text, take)` — the dialog scripts' `Say` line
    /// (`einar.lua`, `kara.lua`; no `DefineAction` record in the shipped GDS).
    fn say(&mut self, args: &[Arg]) {
        let take = args.get(3).and_then(Arg::as_int).unwrap_or(0);
        self.world.cutscenes_mut().say(
            SpeechKind::Say,
            text_or(args, 1),
            text_or(args, 0),
            text_or(args, 2),
            take,
        );
    }

    /// `CScriptActionChoice(textTag, text, Number)`: offer one numbered dialogue choice
    /// (`src: 0x00A36330 [decomp]`, `0x00984AE0`). A later dialog screen reports the chosen
    /// number through `Dialogs::select` (`SF2-SCRIPT-CMD-SETDIALOG`).
    fn choice(&mut self, args: &[Arg]) {
        let number = args.get(2).and_then(Arg::as_int).unwrap_or(0);
        self.world.cutscenes_mut().choose(
            text_or(args, 0),
            text_or(args, 1),
            u32::try_from(number).unwrap_or(0),
        );
    }

    /// `CScriptActionShowChoices`: the script asks for the offered set to be shown
    /// (`src: 0x00A363C0 [decomp]`).
    fn show_choices(&mut self) {
        self.world.cutscenes_mut().show();
    }

    /// `FigureAbilityAdd/Remove{Tag, AbilityId}` (`CScriptActionEntityAbilityAdd/Remove`,
    /// `src: 0x00A20B50/0x00A20B70 [decomp]`): the grant is recorded per tag; the world has no
    /// ability list on a figure yet (`sf2_game::Abilities`).
    fn entity_ability(&mut self, args: &[Arg], add: bool) {
        let (Some(tag), Some(ability)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        let ability = u32::try_from(ability).unwrap_or(0);
        let abilities = self.world.abilities_mut();
        if add {
            abilities.add(tag, ability);
        } else {
            abilities.remove(tag, ability);
        }
    }

    /// `LeverSetEnabled/Disabled{Tag}` (`CScriptActionLeverEnable`,
    /// `src: 0x00A20720 [decomp]`): a non-zero value enables.
    fn lever_enable(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let enabled = args.get(1).and_then(Arg::as_int).unwrap_or(0) != 0;
        self.world.levers_mut().set_enabled(tag, enabled);
    }

    /// `LeverSetOn/Off{Tag}` (`CScriptActionLeverSwitchState`, `src: 0x00A20760 [decomp]`): the
    /// lever's state word.
    fn lever_switch(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        let state = args.get(1).and_then(Arg::as_int).unwrap_or(0);
        self.world.levers_mut().set_state(tag, state);
    }

    // ---------------------------------------------------------------- figure life and the tech tree

    /// `FigureKill{Tag}` (`CScriptActionFigureKill`, `src: 0x00A205A0` → `0x008654F0 [decomp]`):
    /// every living figure carrying the tag takes a lethal hit — the engine builds a damage
    /// request of 32,000 (`0x0080AC80(3, 0x46FA0000)`) and applies it through the figure, so the
    /// ordinary death path runs. The world subtracts the same amount from the health pool.
    fn figure_kill(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        for id in self.living_figures(tag) {
            self.world.change_health(id, -KILL_DAMAGE);
        }
    }

    /// `FigureUnitChange{Tag, UnitId, Level}` (`CScriptActionFigureChangeUnit`,
    /// `src: 0x00A20BB0` → `0x00864910 [decomp]`): each living figure with the tag is rebuilt as the
    /// new unit id in its own unit table — the engine reads the old figure's unit type to choose
    /// NPC (9005) or RTS (9006). The world keeps the entity and replaces unit, level and stats.
    fn figure_change_unit(&mut self, args: &[Arg]) {
        let (Some(tag), Some(unit)) = (
            args.first().and_then(Arg::as_str),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        let level = args.get(2).and_then(Arg::as_int).unwrap_or(1);
        let Some(stack) = self.stack.as_ref().map(Rc::clone) else {
            self.spawns_skipped += 1;
            return;
        };
        let unit = u32::try_from(unit).unwrap_or(0);
        let level = u16::try_from(level.max(1)).unwrap_or(1);
        self.world.change_unit(&stack, tag, unit, level);
    }

    /// `PlayerBuildingAdd{Player, BuildingId}` (`CScriptActionPlayerAddBuilding`,
    /// `src: 0x00A207B0` → `0x00863900 [decomp]`): the id joins the player's build list.
    fn player_add_building(&mut self, args: &[Arg]) {
        let (Some(player), Some(id)) = (
            args.first().and_then(Arg::as_str).map(resolve_player),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        if self.world.has_player(player) {
            if let Ok(id) = u16::try_from(id) {
                self.world.tech_mut().add_building(player, id);
            }
        }
    }

    /// `PlayerBuildingUpgradeAdd{Player, UpgradeId}` (`CScriptActionPlayerAddBuildingUpgrade`,
    /// `src: 0x00A207D0` → `0x00863940 [decomp]`).
    fn player_add_building_upgrade(&mut self, args: &[Arg]) {
        let (Some(player), Some(id)) = (
            args.first().and_then(Arg::as_str).map(resolve_player),
            args.get(1).and_then(Arg::as_int),
        ) else {
            return;
        };
        if self.world.has_player(player) {
            if let Ok(id) = u16::try_from(id) {
                self.world.tech_mut().add_upgrade(player, id);
            }
        }
    }

    /// `PlayerGameOver{Player, DefaultAvatarScriptTag, UILocaTag}` (`CScriptActionPlayerGameOver`,
    /// `src: 0x00A20950` → `0x00863AB0 [decomp]`, which raises the player listener's game-over
    /// notification): the player is out, and the two strings go to the UI
    /// (`SF2-SKIRMISH-VICTORY` reads the same listener for the win).
    fn player_game_over(&mut self, args: &[Arg]) {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return;
        };
        if !self.world.has_player(player) {
            return;
        }
        self.world.script_flags_mut().set_player_out(player);
        self.staging.game_over.push(GameOver {
            player: player.to_string(),
            avatar: text_or(args, 1).to_string(),
            text: text_or(args, 2).to_string(),
        });
    }

    /// `PlayerBuildingTeamTransfer{Player, Team}` (`CScriptActionPlayerVanishRTSUnitsAndBuilding
    /// ChangeTeam`, `src: 0x00A21330` → `0x008657F0 [decomp]`): the player's living figures that
    /// are not the avatar are killed (the engine skips the building and avatar class words), and
    /// the player's buildings take the team's byte.
    fn vanish_rts_change_team(&mut self, args: &[Arg]) {
        let Some(player) = args.first().and_then(Arg::as_str).map(resolve_player) else {
            return;
        };
        if !self.world.has_player(player) {
            return;
        }
        let Some(team) = args.get(1).and_then(Arg::as_str) else {
            return;
        };
        let Some(kind) = self
            .world
            .teams()
            .iter()
            .find(|entry| entry.name == team)
            .map(|entry| entry.kind)
            .filter(|kind| *kind != 0)
        else {
            return;
        };
        let mut kill = Vec::new();
        let mut move_to_team = Vec::new();
        for entity in self.world.entities() {
            if !entity.alive || entity.owner.as_deref() != Some(player) {
                continue;
            }
            match entity.class {
                EntityClass::Building => move_to_team.push(entity.id),
                EntityClass::Figure if !is_avatar(entity) => kill.push(entity.id),
                _ => {}
            }
        }
        for id in kill {
            self.world.change_health(id, -KILL_DAMAGE);
        }
        for id in move_to_team {
            self.world.set_building_team(id, kind);
        }
    }

    /// `EffectStart{Tag, File}` / `EffectStartAtEntityPosition{Tag, File}` /
    /// `EffectStartAddon1...` (`CScriptActionStartEffect`, `src: 0x00A20680` →
    /// `0x00984820 [decomp]`): a visual effect starts at the tag (or at the entity's position when
    /// the third word is true). Nothing plays it yet, so the request is kept for the renderer.
    fn start_effect(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.staging.effects.push(EffectRequest {
            tag: tag.to_string(),
            file: text_or(args, 1).to_string(),
            at_position: args.get(2).and_then(Arg::as_int).unwrap_or(0) != 0,
            start: true,
        });
    }

    /// `EffectStop{Tag}` (`CScriptActionStopEffect`, `src: 0x00A206A0` →
    /// `0x00984850 [decomp]`).
    fn stop_effect(&mut self, args: &[Arg]) {
        let Some(tag) = args.first().and_then(Arg::as_str) else {
            return;
        };
        self.staging.effects.push(EffectRequest {
            tag: tag.to_string(),
            file: String::new(),
            at_position: false,
            start: false,
        });
    }

    /// `SoundGlobalPlayOnce/PlayLooped` and the four ambient forms (`CScriptActionStartSound`,
    /// `src: 0x00A206B0` → `0x00984870`/`0x00984890 [decomp]`): the file, the loop word and — for
    /// the ambient forms — the point and its two ranges are kept for the audio player.
    fn start_sound(&mut self, args: &[Arg]) {
        let file = text_or(args, 0).to_string();
        if file.is_empty() {
            return;
        }
        let ambient = args.len() >= 7 && args.get(1).and_then(Arg::as_f64).is_some();
        let (looped_at, position, falloff) = if ambient {
            (
                6,
                Some([number(args, 1), number(args, 2), number(args, 3)]),
                Some((number(args, 4), number(args, 5))),
            )
        } else {
            (1, None, None)
        };
        self.staging.sounds.push(SoundRequest {
            file,
            looped: args.get(looped_at).and_then(Arg::as_int).unwrap_or(0) != 0,
            position,
            falloff,
            start: true,
        });
    }

    // `CameraStop{}` (`CScriptActionStopStillCamera`, `src: 0x00A20470 [decomp]`) and the rest of
    // the camera track live in `game_world/cutscene.rs` (`SF2-CUT-TRACK`).
}

/// A spawn's arguments in the order each constructor takes them (`src:` the constructor
/// registrations of `CScriptActionSpawnNPC` at `0x00CE7028`, `0x00CE7110`, `0x00CE7200`,
/// `0x00CE72F0`, `0x00CE73E8`, `0x00CE74C8` and of `CScriptActionSpawnRTS` at `0x00CE7620`,
/// `0x00CE7708`, `0x00CE77F8`, `0x00CE78E0` [rtti]; the GDS records are `GdsActionsSpawn.lua`).
/// The **NPC** forms pass the level before the unit id and the **RTS** forms pass the unit id
/// first — the trace carries both (`CScriptActionSpawnNPC('Worker', 12, 303, ...)`,
/// `CScriptActionSpawnRTS('', 96, 5, 'pl_Pact', ...)`).
struct SpawnForm {
    unit: u32,
    level: u16,
    /// The `LRTA` forms: the player whose avatar level the level word is added to.
    relative_to: Option<(String, i32)>,
    category: u32,
    owner: Option<(SpawnOwner, String)>,
    target: WalkTarget,
}

/// What a spawn's owner word names (`GdsActionsSpawn.lua`: `ktTeamParam`, `ktPlayerNameParam`,
/// `ktPlayerKitNameParam`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SpawnOwner {
    /// A player name (`FigureRtsSpawn` and its `ToEntity` form).
    Player,
    /// A team of the clan table (`FigureNpcSpawn` and its `ToEntity` form).
    Team,
    /// A player kit (`FigureRtsKitSpawn` and its `ToEntity` form).
    Kit,
}

/// The unit table of an NPC (chunk 9005) and of an RTS unit (chunk 9006) (`SF2-DB-UNITID`).
const NPC_CATEGORY: u32 = 1;
const RTS_CATEGORY: u32 = 2;

impl SpawnForm {
    fn of(class: &str, args: &[Arg]) -> Option<SpawnForm> {
        let level = |i: usize| -> u16 {
            u16::try_from(args.get(i).and_then(Arg::as_int).unwrap_or(1).max(1)).unwrap_or(1)
        };
        let unit = |i: usize| -> u32 {
            u32::try_from(args.get(i).and_then(Arg::as_int).unwrap_or(0)).unwrap_or(0)
        };
        let signed = |i: usize| args.get(i).and_then(Arg::as_int).unwrap_or(0);
        let point = |x: usize, y: usize| WalkTarget::Point([number(args, x), number(args, y)]);
        let text = |i: usize| args.get(i).and_then(Arg::as_str);
        match (class, args.len()) {
            // NPC relative to the avatar: (Tag, Player, Level, UnitId, X, Y, Team) and
            // (Tag, Player, Level, UnitId, TargetTag, Team) (`FigureNpcSpawnLRTA`,
            // `...ToEntity`; `src: 0x00CE7200, 0x00CE72F0 [rtti]`).
            ("CScriptActionSpawnNPC", 7) => Some(SpawnForm {
                unit: unit(3),
                level: 1,
                relative_to: Some((text(1)?.to_string(), signed(2))),
                category: NPC_CATEGORY,
                owner: Some((SpawnOwner::Team, text(6)?.to_string())),
                target: point(4, 5),
            }),
            ("CScriptActionSpawnNPC", 6) if text(1).is_some() => Some(SpawnForm {
                unit: unit(3),
                level: 1,
                relative_to: Some((text(1)?.to_string(), signed(2))),
                category: NPC_CATEGORY,
                owner: Some((SpawnOwner::Team, text(5)?.to_string())),
                target: WalkTarget::Tag(text(4)?.to_string()),
            }),
            // NPC: (Tag, Level, UnitId, X, Y, Team)
            ("CScriptActionSpawnNPC", 6) => Some(SpawnForm {
                unit: unit(2),
                level: level(1),
                relative_to: None,
                category: NPC_CATEGORY,
                owner: Some((SpawnOwner::Team, text(5)?.to_string())),
                target: point(3, 4),
            }),
            // NPC: (Tag, Level, UnitId, TargetTag, Team)
            ("CScriptActionSpawnNPC", 5) => Some(SpawnForm {
                unit: unit(2),
                level: level(1),
                relative_to: None,
                category: NPC_CATEGORY,
                owner: Some((SpawnOwner::Team, text(4)?.to_string())),
                target: WalkTarget::Tag(text(3)?.to_string()),
            }),
            // RTS: (Tag, UnitId, Level, Player, X, Y)
            ("CScriptActionSpawnRTS", 6) if text(3).is_some() => Some(SpawnForm {
                unit: unit(1),
                level: level(2),
                relative_to: None,
                category: RTS_CATEGORY,
                owner: Some((SpawnOwner::Player, text(3)?.to_string())),
                target: point(4, 5),
            }),
            // RTS kit: (Tag, UnitId, Level, X, Y, Kit)
            ("CScriptActionSpawnRTS", 6) => Some(SpawnForm {
                unit: unit(1),
                level: level(2),
                relative_to: None,
                category: RTS_CATEGORY,
                owner: Some((SpawnOwner::Kit, text(5)?.to_string())),
                target: point(3, 4),
            }),
            // RTS: (Tag, UnitId, Level, Player, TargetTag)
            ("CScriptActionSpawnRTS", 5) if text(2).is_none() => Some(SpawnForm {
                unit: unit(1),
                level: level(2),
                relative_to: None,
                category: RTS_CATEGORY,
                owner: Some((SpawnOwner::Player, text(3)?.to_string())),
                target: WalkTarget::Tag(text(4)?.to_string()),
            }),
            // RTS kit: (Tag, Level, UnitId, TargetTag, Kit) — the level comes first here
            // (`src: 0x00CE78E0 [rtti]`: `(string, uint, string, uint, string)`).
            ("CScriptActionSpawnRTS", 5) => Some(SpawnForm {
                unit: unit(3),
                level: level(1),
                relative_to: None,
                category: RTS_CATEGORY,
                owner: Some((SpawnOwner::Kit, text(4)?.to_string())),
                target: WalkTarget::Tag(text(2)?.to_string()),
            }),
            _ => None,
        }
    }
}

/// The unit type word that marks an RTS unit (`tEnums.kiUnitTypeRts`:
/// `GdsparamsEnums.lua`, "UnitType" 2 in `GdsparamsMisc.lua`).
const RTS_UNIT_TYPE: i32 = 2;

/// The damage `FigureKill` applies (`src: 0x008654F0 [decomp]`: the engine builds a damage request
/// with `FUN_0080AC80(3, 0x46FA0000)`, and `0x46FA0000` is 32,000.0f). Any health pool a shipped
/// figure carries is far below it, so the hit is lethal.
const KILL_DAMAGE: f32 = 32_000.0;

/// `round(current x 100 / max + 0.5)`, and 0 when the pool is empty (`src: 0x00A125A0 [decomp]`:
/// the compare against 0.0, then `current x 100 / max + 0.5` through the float-to-int helper).
fn pool_percent(current: f32, max: f32) -> i64 {
    if max == 0.0 {
        return 0;
    }
    f64::from(current * 100.0 / max + 0.5).trunc() as i64
}

/// Is the entity an avatar? The engine marks it with the figure class word 3 at `+0xdc`
/// (`src: 0x00A0F6C0 [decomp]`); the world knows the avatar as unit category 4
/// (`SF2-WORLD-AVATAR`).
fn is_avatar(entity: &sf2_game::Entity) -> bool {
    entity.unit.map(|unit| unit.category) == Some(4)
}

/// The circle a range condition asks about: `(range, point, avatar flag)`. Both forms share the
/// first two parameters after the name; the point form's two floats follow, the entity form's
/// target tag sits where they would be (`src:` the constructor registrations
/// `0x00CDAA80/0x00CDAB70 [rtti]`).
fn circle_target(world: &GameWorld, args: &[Arg], at: usize) -> Option<(f32, [f32; 2], i32)> {
    let range = number(args, at);
    match args.get(at + 1) {
        Some(Arg::Str(tag)) => {
            let point = world.resolve_point(&WalkTarget::Tag(tag.to_string()))?;
            Some((
                range,
                point,
                args.get(at + 2).and_then(Arg::as_int).unwrap_or(0),
            ))
        }
        _ => Some((
            range,
            [number(args, at + 1), number(args, at + 2)],
            args.get(at + 3).and_then(Arg::as_int).unwrap_or(0),
        )),
    }
}

/// One argument as text, empty when it is not a string.
fn text_or(args: &[Arg], at: usize) -> &str {
    args.get(at).and_then(Arg::as_str).unwrap_or_default()
}

/// One argument as a float, 0 when it is missing or not a number.
fn number(args: &[Arg], at: usize) -> f32 {
    args.get(at)
        .and_then(Arg::as_f64)
        .map_or(0.0, |value| value as f32)
}

/// The player a script's name means: the word `default` is a parameter the script left out, and the
/// definitions fill the human player in (`SF2-SCRIPT-WORLD-PLAYERS`, `SF2-WORLD-PLAYERS`;
/// `src: [data gdsparamsystem.lua:246, gdsparamsmisc.lua:143]`).
fn resolve_player(player: &str) -> &str {
    if player == DEFAULT_WORD {
        DEFAULT_PLAYER
    } else {
        player
    }
}

fn count_at_least(count: usize, amount: i32) -> bool {
    i64::try_from(count).map_or(true, |count| count >= i64::from(amount))
}

/// The engine class names this adapter answers, each as one match pattern. Every name is an
/// engine class the shipped definitions or the exe's Lua binding carries (`classes.rs`); the rule
/// behind each is a section of `SF2-SCRIPT.md`.
mod engine {
    /// `CScriptConditionQuestState` (`SF2-SCRIPT-CMD-QUESTSTATE`).
    pub const QUEST_STATE: &str = "CScriptConditionQuestState";
    /// `CScriptConditionPlayerHasItem` (`SF2-SCRIPT-CMD-PLAYERGIVEITEM`).
    pub const PLAYER_HAS_ITEM: &str = "CScriptConditionPlayerHasItem";
    /// `CScriptConditionDialogStarted` (`SF2-SCRIPT-CMD-SETDIALOG`).
    pub const DIALOG_STARTED: &str = "CScriptConditionDialogStarted";
    /// `CScriptConditionDialogSelected`.
    pub const DIALOG_SELECTED: &str = "CScriptConditionDialogSelected";
    /// `CScriptConditionDialogStopped`.
    pub const DIALOG_STOPPED: &str = "CScriptConditionDialogStopped";
    /// `CScriptConditionPlayerFigureCount` (`SF2-SCRIPT-WORLD-COUNTS`).
    pub const FIGURE_COUNT: &str = "CScriptConditionPlayerFigureCount";
    /// `CScriptConditionPlayerBuildingCount`.
    pub const BUILDING_COUNT: &str = "CScriptConditionPlayerBuildingCount";
    /// `CScriptConditionPlayerBuildingExists`.
    pub const BUILDING_EXISTS: &str = "CScriptConditionPlayerBuildingExists";

    /// `CScriptActionSetQuestState` (`SF2-SCRIPT-CMD-QUESTSTATE`).
    pub const SET_QUEST_STATE: &str = "CScriptActionSetQuestState";
    /// `CScriptActionPlayerGiveItem` (`SF2-SCRIPT-CMD-PLAYERGIVEITEM`).
    pub const GIVE_ITEM: &str = "CScriptActionPlayerGiveItem";
    /// `CScriptActionPlayerTakeItem`.
    pub const TAKE_ITEM: &str = "CScriptActionPlayerTakeItem";
    /// `CScriptActionPlayerTransferGood` (`SF2-SCRIPT-CMD-TRANSFERGOOD`).
    pub const TRANSFER_GOOD: &str = "CScriptActionPlayerTransferGood";
    /// `CScriptActionTransferPlayerkit` (`SF2-SCRIPT-CMD-TRANSFERPLAYERKIT`).
    pub const TRANSFER_PLAYERKIT: &str = "CScriptActionTransferPlayerkit";
    /// `CScriptActionRequestDialogBegin`.
    pub const BEGIN_DIALOG: &str = "CScriptActionRequestDialogBegin";
    /// `CScriptActionDialogRequestEnd`.
    pub const DIALOG_REQUEST_END: &str = "CScriptActionDialogRequestEnd";
    /// `CScriptActionSetDialog` (`SF2-SCRIPT-CMD-SETDIALOG`).
    pub const SET_DIALOG: &str = "CScriptActionSetDialog";
    /// `CScriptActionDialogEnable`.
    pub const DIALOG_ENABLE: &str = "CScriptActionDialogEnable";
    /// `CScriptActionPlayOneTimeAnim` (`SF2-SCRIPT-CMD-PLAYONETIMEANIM`).
    pub const PLAY_ANIM: &str = "CScriptActionPlayOneTimeAnim";
    /// `CScriptActionFigureSetUnswappable` (`SF2-SCRIPT-CMD-FIGURESETUNSWAPPABLE`).
    pub const SET_UNSWAPPABLE: &str = "CScriptActionFigureSetUnswappable";
    /// `CScriptActionPortalEnable` (`SF2-SCRIPT-CMD-PORTALENABLE`).
    pub const PORTAL_ENABLE: &str = "CScriptActionPortalEnable";
    /// `CScriptActionPortalDisable`.
    pub const PORTAL_DISABLE: &str = "CScriptActionPortalDisable";
    /// `CScriptActionPlatformTravelEnable` (`SF2-SCRIPT-CMD-PLATFORM-TRAVEL-ENABLE`).
    pub const TRAVEL_ENABLE: &str = "CScriptActionPlatformTravelEnable";
    /// `CScriptActionPlayerSwitchPlatform` (`SF2-SCRIPT-CMD-PLAYERSWITCHPLATFORM`).
    pub const SWITCH_PLATFORM: &str = "CScriptActionPlayerSwitchPlatform";
    /// `CScriptActionPlayerAddTravelStone` (`SF2-SCRIPT-CMD-PLAYERADDTRAVELSTONE`).
    pub const ADD_TRAVEL_STONE: &str = "CScriptActionPlayerAddTravelStone";
    /// `CScriptActionFOWDiscover` (`SF2-SCRIPT-CMD-FOWDISCOVER`).
    pub const FOW_DISCOVER: &str = "CScriptActionFOWDiscover";

    /// `CScriptConditionHasManaHealth` (`SF2-SCRIPT-CMD-HASMANAHEALTH`).
    pub const HAS_MANA_HEALTH: &str = "CScriptConditionHasManaHealth";
    /// `CScriptConditionFigureHasJob` (`SF2-SCRIPT-CMD-FIGUREHASJOB`).
    pub const FIGURE_HAS_JOB: &str = "CScriptConditionFigureHasJob";
    /// `CScriptConditionLeverState` (`SF2-SCRIPT-CMD-LEVERSTATE`).
    pub const LEVER_STATE: &str = "CScriptConditionLeverState";
    /// `CScriptConditionScriptTagInRectRange` (`SF2-SCRIPT-CMD-SCRIPTTAGINRECTRANGE`).
    pub const IN_RECT: &str = "CScriptConditionScriptTagInRectRange";
    /// `CScriptConditionAnyFigureInCircleRange`.
    pub const ANY_FIGURE_IN_CIRCLE: &str = "CScriptConditionAnyFigureInCircleRange";
    /// `CScriptConditionPlayerInCircleRange`.
    pub const PLAYER_IN_CIRCLE: &str = "CScriptConditionPlayerInCircleRange";
    /// `CScriptConditionTeamInCircleRange`.
    pub const TEAM_IN_CIRCLE: &str = "CScriptConditionTeamInCircleRange";
    /// `CScriptConditionPlayerBuildingInCircleRange`.
    pub const PLAYER_BUILDING_IN_CIRCLE: &str = "CScriptConditionPlayerBuildingInCircleRange";

    /// `CScriptActionHealthModify`: the class name the shipped definitions pass; the exe's RTTI
    /// class is `CScriptActionHealthManaModify` (`src: 0x009E41B0 [decomp]` registers it under
    /// that name), so both spellings answer (`SF2-SCRIPT-CMD-HEALTHMODIFY`).
    pub const HEALTH_MODIFY: &str = "CScriptActionHealthModify";
    /// The engine class's own name (`0x009E41B0 [decomp]`).
    pub const HEALTH_MANA_MODIFY: &str = "CScriptActionHealthManaModify";
    /// `CScriptActionAttack` (`SF2-SCRIPT-CMD-ATTACK`).
    pub const ATTACK: &str = "CScriptActionAttack";
    /// `CScriptActionHoldPosition` (`SF2-SCRIPT-CMD-HOLDPOSITION`).
    pub const HOLD_POSITION: &str = "CScriptActionHoldPosition";
    /// `CScriptActionFigureLookAt` (`SF2-SCRIPT-CMD-FIGURELOOKATDIRECTION`).
    pub const FIGURE_LOOK_AT: &str = "CScriptActionFigureLookAt";
    /// `CScriptActionPlaceObject` (`SF2-SCRIPT-CMD-OBJECTSPAWN`).
    pub const PLACE_OBJECT: &str = "CScriptActionPlaceObject";
    /// `CScriptActionChangeObject` (`SF2-SCRIPT-CMD-OBJECTVANISH`).
    pub const CHANGE_OBJECT: &str = "CScriptActionChangeObject";
    /// `CScriptActionCutSceneBegin`.
    pub const CUTSCENE_BEGIN: &str = "CScriptActionCutSceneBegin";
    /// `CScriptActionCutSceneEnd`.
    pub const CUTSCENE_END: &str = "CScriptActionCutSceneEnd";
    /// `CScriptActionCutSceneOutCry`.
    pub const CUTSCENE_OUTCRY: &str = "CScriptActionCutSceneOutCry";
    /// `CScriptActionSay`: the dialog scripts construct it directly (not a GDS command).
    pub const SAY: &str = "CScriptActionSay";
    /// `CScriptActionChoice`.
    pub const CHOICE: &str = "CScriptActionChoice";
    /// `CScriptActionShowChoices`.
    pub const SHOW_CHOICES: &str = "CScriptActionShowChoices";
    /// `CScriptActionEntityAbilityAdd`.
    pub const ENTITY_ABILITY_ADD: &str = "CScriptActionEntityAbilityAdd";
    /// `CScriptActionEntityAbilityRemove`.
    pub const ENTITY_ABILITY_REMOVE: &str = "CScriptActionEntityAbilityRemove";
    /// `CScriptActionLeverEnable`.
    pub const LEVER_ENABLE: &str = "CScriptActionLeverEnable";
    /// `CScriptActionLeverSwitchState`.
    pub const LEVER_SWITCH: &str = "CScriptActionLeverSwitchState";
    /// `CScriptActionSpawnNPC` (`SF2-SCRIPT-CMD-SPAWNNPC`).
    pub const SPAWN_NPC: &str = "CScriptActionSpawnNPC";
    /// `CScriptActionSpawnRTS`.
    pub const SPAWN_RTS: &str = "CScriptActionSpawnRTS";
    /// `CScriptActionCommandGoto` (`SF2-SCRIPT-CMD-FIGURERUNTOENTITY`).
    pub const COMMAND_GOTO: &str = "CScriptActionCommandGoto";
    /// `CScriptActionPlayerHeroAdd` (`SF2-SCRIPT-CMD-HEROES`).
    pub const HERO_ADD: &str = "CScriptActionPlayerHeroAdd";
    /// `CScriptActionPlayerHeroRemove`.
    pub const HERO_REMOVE: &str = "CScriptActionPlayerHeroRemove";
    /// `CScriptActionSpawnHero`.
    pub const SPAWN_HERO: &str = "CScriptActionSpawnHero";
    /// `CScriptActionSpawnAvatar` (`SF2-SCRIPT-CMD-SPAWNAVATAR`).
    pub const SPAWN_AVATAR: &str = "CScriptActionSpawnAvatar";
    /// `CScriptConditionHeroHasItemEquipped`.
    pub const HERO_HAS_ITEM: &str = "CScriptConditionHeroHasItemEquipped";
    /// `CScriptConditionTutorialAvatarHasItemEquipped`.
    pub const AVATAR_HAS_ITEM: &str = "CScriptConditionTutorialAvatarHasItemEquipped";
    /// `CScriptConditionTutorialAvatarHasSkill`.
    pub const AVATAR_HAS_SKILL: &str = "CScriptConditionTutorialAvatarHasSkill";
    /// `CScriptConditionTutorialAvatarHasMinLevel`.
    pub const AVATAR_HAS_LEVEL: &str = "CScriptConditionTutorialAvatarHasMinLevel";
    /// `CScriptConditionTutorialGetSkillPointsLeft`.
    pub const SKILL_POINTS_LEFT: &str = "CScriptConditionTutorialGetSkillPointsLeft";
    /// `CScriptConditionTutorialSpellMemorized` (`SF2-SPELLS-MEM-D-CONDITION`).
    pub const SPELL_MEMORIZED: &str = "CScriptConditionTutorialSpellMemorized";
    /// `ScriptActionGiveAvatarXP`: the name the shipped `AvatarXPGive` record passes.
    pub const GIVE_AVATAR_XP: &str = "ScriptActionGiveAvatarXP";
    /// `CScriptActionGiveAvatarXP`: the exe's RTTI name (`src: 0x00CFB288 [rtti]`).
    pub const GIVE_AVATAR_XP_SHORT: &str = "CScriptActionGiveAvatarXP";
    /// `CScriptConditionScriptTagIsFighting` (`SF2-SCRIPT-CMD-FIGUREISFIGHTING`).
    pub const IS_FIGHTING: &str = "CScriptConditionScriptTagIsFighting";
    /// `CScriptActionFigureTeleport` (`SF2-SCRIPT-CMD-FIGURETELEPORT`).
    pub const TELEPORT: &str = "CScriptActionFigureTeleport";
    /// `CScriptActionFigureChangeTeam` (`SF2-SCRIPT-CMD-FIGURETEAMTRANSFER`).
    pub const CHANGE_TEAM: &str = "CScriptActionFigureChangeTeam";
    /// `CScriptActionFigureHideWeapons` (`SF2-SCRIPT-CMD-STAGING`).
    pub const HIDE_WEAPONS: &str = "CScriptActionFigureHideWeapons";
    /// `CScriptActionFigureJobTalk`.
    pub const JOB_TALK: &str = "CScriptActionFigureJobTalk";
    /// `CScriptActionFigureRenderOnly`.
    pub const RENDER_ONLY: &str = "CScriptActionFigureRenderOnly";
    /// `CScriptActionFigureRenderOnlyUnhide`.
    pub const RENDER_ALL: &str = "CScriptActionFigureRenderOnlyUnhide";
    /// `CScriptActionCombatTurnOffAll` (`SF2-SCRIPT-CMD-COMBATOFF`).
    pub const COMBAT_OFF: &str = "CScriptActionCombatTurnOffAll";
    /// `CScriptActionFigureStopJob`.
    pub const STOP_JOB: &str = "CScriptActionFigureStopJob";
    /// `CScriptActionFigureChangePlayer`.
    pub const CHANGE_PLAYER: &str = "CScriptActionFigureChangePlayer";
    /// `CScriptActionAddCameraTake`.
    pub const CAMERA_TAKE: &str = "CScriptActionAddCameraTake";
    /// `CScriptActionCameraTrackBegin`.
    pub const CAMERA_PLAY: &str = "CScriptActionCameraTrackBegin";
    /// `CScriptActionCameraTrackEnd`.
    pub const CAMERA_CLEAR: &str = "CScriptActionCameraTrackEnd";
    /// `CScriptActionSetStillCamera` (`CameraSet`, `SF2-CUT-STILL`).
    pub const CAMERA_SET: &str = "CScriptActionSetStillCamera";
    /// `CScriptActionSetCamera` (the tutorial camera, `SF2-CUT-TUTORIALCAM`).
    pub const SET_CAMERA: &str = "CScriptActionSetCamera";
    /// `CScriptActionSetCurrentTake` (`CameraTakePlay`, `SF2-CUT-TRACK`).
    pub const SET_CURRENT_TAKE: &str = "CScriptActionSetCurrentTake";
    /// `CScriptActionStopStillCamera` (`SF2-SCRIPT-CMD-STAGING`).
    pub const STOP_STILL_CAMERA: &str = "CScriptActionStopStillCamera";
    /// `CScriptConditionPlayerHasGood` (`SF2-SCRIPT-CMD-PLAYERHASGOOD`).
    pub const PLAYER_HAS_GOOD: &str = "CScriptConditionPlayerHasGood";
    /// `CScriptConditionPlayerUnitExists` (`PlayerHasUnitAmount`, `SF2-SCRIPT-CMD-PLAYERUNITEXISTS`).
    pub const PLAYER_UNIT_EXISTS: &str = "CScriptConditionPlayerUnitExists";
    /// `CScriptConditionUnitInCircleRange` (`SF2-SCRIPT-CMD-UNITCHANGERANGE`).
    pub const UNIT_IN_CIRCLE: &str = "CScriptConditionUnitInCircleRange";
    /// `CScriptConditionWorkerHaveJob` (`SF2-SCRIPT-CMD-WORKERJOB`).
    pub const WORKER_HAVE_JOB: &str = "CScriptConditionWorkerHaveJob";
    /// `CScriptConditionAvatarIsFemale` (`SF2-SCRIPT-CMD-AVATARISFEMALE`).
    pub const AVATAR_IS_FEMALE: &str = "CScriptConditionAvatarIsFemale";
    /// `CScriptConditionTutorialGetBuildHouseMouseToolActive` (`BuildingIsAboutToBeBuilt`).
    pub const BUILDING_ABOUT_TO_BE_BUILT: &str =
        "CScriptConditionTutorialGetBuildHouseMouseToolActive";
    /// `CScriptActionFigureKill` (`SF2-SCRIPT-CMD-FIGUREKILL`).
    pub const FIGURE_KILL: &str = "CScriptActionFigureKill";
    /// `CScriptActionFigureChangeUnit` (`SF2-SCRIPT-CMD-FIGURECHANGEUNIT`).
    pub const FIGURE_CHANGE_UNIT: &str = "CScriptActionFigureChangeUnit";
    /// `CScriptActionActivateClan` (`SF2-SCRIPT-CMD-ACTIVATECLAN`).
    pub const ACTIVATE_CLAN: &str = "CScriptActionActivateClan";
    /// `CScriptActionPlayerAddBuilding` (`SF2-SCRIPT-CMD-PLAYERADDBUILDING`).
    pub const PLAYER_ADD_BUILDING: &str = "CScriptActionPlayerAddBuilding";
    /// `CScriptActionPlayerAddBuildingUpgrade`.
    pub const PLAYER_ADD_BUILDING_UPGRADE: &str = "CScriptActionPlayerAddBuildingUpgrade";
    /// `CScriptActionPlayerGameOver` (`SF2-SCRIPT-CMD-PLAYERGAMEOVER`).
    pub const PLAYER_GAME_OVER: &str = "CScriptActionPlayerGameOver";
    /// `CScriptActionPlayerVanishRTSUnitsAndBuildingChangeTeam`.
    pub const VANISH_RTS: &str = "CScriptActionPlayerVanishRTSUnitsAndBuildingChangeTeam";
    /// `CScriptActionStartEffect` (`SF2-SCRIPT-CMD-STAGING`).
    pub const START_EFFECT: &str = "CScriptActionStartEffect";
    /// `CScriptActionStopEffect`.
    pub const STOP_EFFECT: &str = "CScriptActionStopEffect";
    /// `CScriptActionStartSound`.
    pub const START_SOUND: &str = "CScriptActionStartSound";
    /// `CScriptActionEntityLootAdd` (`SF2-LOOT-E-SCRIPT`).
    pub const LOOT_ADD: &str = "CScriptActionEntityLootAdd";
    /// `CScriptActionEntityLootRemove` (`SF2-LOOT-E-SCRIPT`).
    pub const LOOT_REMOVE: &str = "CScriptActionEntityLootRemove";
    /// `CScriptActionFigureLootableDirectly` (`SF2-LOOT-E-SCRIPT`, `conf: low`).
    pub const LOOTABLE_DIRECTLY: &str = "CScriptActionFigureLootableDirectly";
    /// `CScriptConditionDialogLootIsVisible` (`SF2-LOOT-D-DIALOG`).
    pub const LOOT_DIALOG_VISIBLE: &str = "CScriptConditionDialogLootIsVisible";
    /// `CScriptConditionTutorialIsLootDialogVisible` (`SF2-LOOT-D-DIALOG`).
    pub const TUTORIAL_LOOT_DIALOG_VISIBLE: &str = "CScriptConditionTutorialIsLootDialogVisible";
    /// `CScriptActionTutorialSay` (`TutorialTaskTextShow`/`TutorialInfoTextShow`,
    /// `SF2-SCRIPT-CMD-TUTORIAL`).
    pub const TUTORIAL_SAY: &str = "CScriptActionTutorialSay";
    /// `CScriptActionTutorialSetSolved` (`TutorialTaskSetSolved`).
    pub const TUTORIAL_SET_SOLVED: &str = "CScriptActionTutorialSetSolved";
    /// `CScriptActionSetTutorialState` (`TutorialStateSet`).
    pub const SET_TUTORIAL_STATE: &str = "CScriptActionSetTutorialState";
    /// `CScriptActionResetTutorialState` (`TutorialStateClear`).
    pub const RESET_TUTORIAL_STATE: &str = "CScriptActionResetTutorialState";
    /// `CScriptActionTutorialSetUIMarker` (`TutorialUIPointerShow`).
    pub const TUTORIAL_SET_MARKER: &str = "CScriptActionTutorialSetUIMarker";
    /// `CScriptActionTutorialResetUIMarker` (`TutorialUIPointerHide`).
    pub const TUTORIAL_RESET_MARKER: &str = "CScriptActionTutorialResetUIMarker";
    /// `CScriptActionStartVisualTimer` (`VisualTimerStart`).
    pub const START_VISUAL_TIMER: &str = "CScriptActionStartVisualTimer";
    /// `CScriptActionStopVisualTimer` (`VisualTimerStop`).
    pub const STOP_VISUAL_TIMER: &str = "CScriptActionStopVisualTimer";
    /// `CScriptActionStopSound` (`SoundStop`).
    pub const STOP_SOUND: &str = "CScriptActionStopSound";
    /// `CScriptConditionTutorialStateSet` (`TutorialStateIsSet`).
    pub const TUTORIAL_STATE_SET: &str = "CScriptConditionTutorialStateSet";
    /// `CScriptConditionTutorialIsTextOnScreen` (`TutorialTaskTextIsOnScreen`).
    pub const TUTORIAL_TEXT_ON_SCREEN: &str = "CScriptConditionTutorialIsTextOnScreen";
    /// `CScriptConditionTutorialIsTextFinished` (`TutorialTextIsFinished`).
    pub const TUTORIAL_TEXT_FINISHED: &str = "CScriptConditionTutorialIsTextFinished";
    /// `CScriptConditionTutorialEquipmentDialogVisible` (`DialogEquipmentIsVisible` family).
    pub const TUTORIAL_EQUIPMENT_PAGE: &str = "CScriptConditionTutorialEquipmentDialogVisible";
    /// `CScriptConditionTutorialQuestbookDialogVisible` (`DialogQuestBookIsVisible` family).
    pub const TUTORIAL_QUESTBOOK_PAGE: &str = "CScriptConditionTutorialQuestbookDialogVisible";
    /// `CScriptConditionTutorialInventoryPageSelected` (`DialogHeroEquipmentIsSelected`).
    pub const TUTORIAL_INVENTORY_PAGE: &str = "CScriptConditionTutorialInventoryPageSelected";
    /// `CScriptConditionTutorialFigureSelected` (`FigureIsSelected`).
    pub const TUTORIAL_FIGURE_SELECTED: &str = "CScriptConditionTutorialFigureSelected";
    /// `CScriptConditionTutorialUnitAmountSelected` (`PlayerUnitIsAmountSelected`).
    pub const TUTORIAL_UNIT_AMOUNT_SELECTED: &str = "CScriptConditionTutorialUnitAmountSelected";
    /// `CScriptConditionTutorialGroupContainsUnits` (`PlayerUnitIsInGroup`).
    pub const TUTORIAL_GROUP_UNITS: &str = "CScriptConditionTutorialGroupContainsUnits";
    /// `CScriptConditionTutorialGetBuildingTypeSelected` (`BuildingIsSelected`).
    pub const TUTORIAL_BUILDING_SELECTED: &str = "CScriptConditionTutorialGetBuildingTypeSelected";
    /// `CScriptConditionTutorialIsCameraActive` (`TutorialCameraIsIn3rdPersonView`).
    pub const TUTORIAL_CAMERA_ACTIVE: &str = "CScriptConditionTutorialIsCameraActive";
    /// `CScriptConditionVisualTimerActive` (`VisualTimerIsActive`).
    pub const VISUAL_TIMER_ACTIVE: &str = "CScriptConditionVisualTimerActive";
    /// `CScriptConditionTutorialFigureIsFollowing` (`FigureIsFollowing`,
    /// `SF2-SCRIPT-CMD-FOLLOW`).
    pub const IS_FOLLOWING: &str = "CScriptConditionTutorialFigureIsFollowing";
    /// `CScriptActionFigureFollow` (`FigureFollowEntity`, `SF2-SCRIPT-CMD-FOLLOW`).
    pub const FIGURE_FOLLOW: &str = "CScriptActionFigureFollow";
    /// `CScriptActionTeleport2StoredPosition` (`CutsceneFigureTeleportBack`,
    /// `SF2-SCRIPT-CMD-FIGUREBACK`).
    pub const TELEPORT_BACK: &str = "CScriptActionTeleport2StoredPosition";
    /// `CScriptActionTeamSetCommonSight` (`FogOfWarTeamAdd`/`Remove`,
    /// `SF2-SCRIPT-CMD-COMMONSIGHT`).
    pub const COMMON_SIGHT: &str = "CScriptActionTeamSetCommonSight";
    /// `CScriptActionMinimapAlert` (`MinimapAlertSet{,ToEntity}`,
    /// `SF2-SCRIPT-CMD-MINIMAPALERT`).
    pub const MINIMAP_ALERT: &str = "CScriptActionMinimapAlert";
    /// `CScriptActionKillAllRTSUnits` (`PlayerRtsUnitKillInRange{,ToEntity}`,
    /// `SF2-SCRIPT-CMD-KILLALLRTS`).
    pub const KILL_ALL_RTS: &str = "CScriptActionKillAllRTSUnits";
    /// `CScriptActionAtmoZoneChangeType` (`AtmoZoneChange`, `SF2-SCRIPT-CMD-ATMOZONE`).
    pub const ATMO_ZONE_CHANGE: &str = "CScriptActionAtmoZoneChangeType";
    /// `CScriptActionAiDeActivateClan` (`AIPlayerDeactivate`, `SF2-SCRIPT-CMD-DEACTIVATECLAN`).
    pub const AI_DEACTIVATE_CLAN: &str = "CScriptActionAiDeActivateClan";
    /// `CScriptActionAiClearEnemyList` (`AIEnemyListClear`, `SF2-SCRIPT-CMD-AIACTIONS`).
    pub const AI_CLEAR_ENEMY_LIST: &str = "CScriptActionAiClearEnemyList";
    /// `CScriptActionAiAddEnemy` (`AIEnemyAdd`).
    pub const AI_ADD_ENEMY: &str = "CScriptActionAiAddEnemy";
    /// `CScriptActionAiRemoveEnemy` (`AIEnemyRemove`).
    pub const AI_REMOVE_ENEMY: &str = "CScriptActionAiRemoveEnemy";
    /// `CScriptActionAiSetClanParameterAttackFrequency` (`AIAttackFrequencySet`).
    pub const AI_SET_ATTACK_FREQUENCY: &str = "CScriptActionAiSetClanParameterAttackFrequency";
    /// `CScriptActionAiSetClanParameterTroupsize` (`AITroupSizeSet`).
    pub const AI_SET_TROUP_SIZE: &str = "CScriptActionAiSetClanParameterTroupsize";
    /// `CScriptActionAiSetClanParameterMilitaryOffensive` (`AIMilitaryOffensiveSet`).
    pub const AI_SET_MILITARY_OFFENSIVE: &str = "CScriptActionAiSetClanParameterMilitaryOffensive";
    /// `CScriptActionAiSetClanParameterConstructionOffensive` (`AIConstructionOffensiveSet`).
    pub const AI_SET_CONSTRUCTION_OFFENSIVE: &str =
        "CScriptActionAiSetClanParameterConstructionOffensive";
    /// `CScriptActionAiSetClanParameterLevel` (`AILevelSet`).
    pub const AI_SET_LEVEL: &str = "CScriptActionAiSetClanParameterLevel";
    /// `CScriptActionAiSetClanParameterGeneric` (`AIUnitTimerSet`, `Type = 6`).
    pub const AI_SET_PARAMETER: &str = "CScriptActionAiSetClanParameterGeneric";
    /// `CScriptActionAiFullTechtree` (`AITechTreeGiveAll`).
    pub const AI_FULL_TECH_TREE: &str = "CScriptActionAiFullTechtree";
    /// `CScriptActionAiAddToTechtree` (`AITechTreeAddBuilding{,Upgrade}`).
    pub const AI_ADD_TO_TECH_TREE: &str = "CScriptActionAiAddToTechtree";
    /// `CScriptActionFigureCastSpell` (`FigureCastSpell{,ToEntity}`, `TeamCastSpell{,ToEntity}`,
    /// `SF2-SCRIPT-CMD-FIGURECASTSPELL`).
    pub const FIGURE_CAST_SPELL: &str = "CScriptActionFigureCastSpell";
    /// `CScriptActionPlayerKillCountInc` (`PlayerNPC/RTSKillCountIncrease`,
    /// `SF2-SCRIPT-CMD-KILLCOUNT`).
    pub const PLAYER_KILL_COUNT: &str = "CScriptActionPlayerKillCountInc";
    /// `CScriptActionPlayerSubMoney` (`AvatarGoldTake`/`AvatarSilverTake`,
    /// `SF2-SCRIPT-CMD-MONEY`).
    pub const PLAYER_SUB_MONEY: &str = "CScriptActionPlayerSubMoney";
    /// `CScriptConditionPlayerHasMoney` (`AvatarHasGold`/`AvatarHasSilver`,
    /// `SF2-SCRIPT-CMD-MONEY`).
    pub const PLAYER_HAS_MONEY: &str = "CScriptConditionPlayerHasMoney";
    /// `CScriptConditionIsDaytimeBetween` (`TimeIsBetween`, `SF2-SCRIPT-CMD-DAYTIME`).
    pub const IS_DAYTIME_BETWEEN: &str = "CScriptConditionIsDaytimeBetween";
    /// `CScriptActionWeatherSet` (`WeatherChange`/`WeatherSetForever`,
    /// `SF2-SCRIPT-CMD-WEATHER`).
    pub const WEATHER_SET: &str = "CScriptActionWeatherSet";
    /// `CScriptActionThirdPersonFigureLookAtDirection` (`AvatarFollowCameraDirectionUpdate`,
    /// `SF2-SCRIPT-CMD-LOOKBEHIND`).
    pub const THIRD_PERSON_LOOK: &str = "CScriptActionThirdPersonFigureLookAtDirection";
    /// `CScriptConditionScriptTagHasHate` (`FigureHasHate`, `SF2-SCRIPT-CMD-HATE`).
    pub const HAS_HATE: &str = "CScriptConditionScriptTagHasHate";
    /// `CScriptActionClearAllHate` (`FigureHateClear`, `SF2-SCRIPT-CMD-HATE`).
    pub const CLEAR_HATE: &str = "CScriptActionClearAllHate";
    /// `CScriptActionFOWCover` (`FogOfWarCloak`, `SF2-SCRIPT-CMD-FOWCOVER`).
    pub const FOW_COVER: &str = "CScriptActionFOWCover";
    /// `CScriptActionPlayerChangeTeam` (`PlayerTeamTransfer`,
    /// `SF2-SCRIPT-CMD-PLAYERTEAMTRANSFER`).
    pub const PLAYER_CHANGE_TEAM: &str = "CScriptActionPlayerChangeTeam";
    /// `CScriptActionKillBuilding` (`BuildingDestroy`, `SF2-SCRIPT-CMD-KILLBUILDING`).
    pub const KILL_BUILDING: &str = "CScriptActionKillBuilding";
}

impl ScriptWorld for GameWorld {
    /// The world's tick plus the step now running (`SF2-SCRIPT-WORLD-CLOCK`): the first step is 1,
    /// as the recording world's is.
    fn clock(&mut self) -> Option<u64> {
        Some(self.world.tick().saturating_add(1))
    }

    /// The world's tick follows the script step (`SF2-SCRIPT-WORLD-CLOCK`).
    fn end_step(&mut self) {
        self.step_world();
    }

    /// The three camera-track classes reach this typed hook (`runtime.rs::WORLD_CALLS`); they land
    /// in the same [`Staging`]'s camera track the class-name path writes, so the camera lane reads
    /// one record (`SF2-CUT-TRACK`).
    fn camera(&mut self, what: Camera, _camera_class: &str, args: &[Arg]) {
        match what {
            Camera::Play => self.play_camera_track(),
            Camera::Clear => self.clear_camera_track(),
            Camera::AddTake => self.add_camera_take(args),
        }
    }

    fn figure_exists(&mut self, tag: &str) -> bool {
        self.world.entities_tagged(tag).next().is_some()
    }

    fn figure_alive(&mut self, tag: &str) -> bool {
        self.world.living_tagged(tag).next().is_some()
    }

    /// `GetEntityX/Y` are the record's first and third position floats (`SF2-SCRIPT-ENTITYSCRIPTS`:
    /// the map stores `(x, height, y)`).
    fn figure_position(&mut self, tag: &str) -> Option<(f64, f64)> {
        self.world
            .living_tagged(tag)
            .next()
            .map(|e| (f64::from(e.position[0]), f64::from(e.position[2])))
    }

    fn figures_with_tag(&mut self, tag: &str) -> Vec<(f64, f64)> {
        self.world
            .living_tagged(tag)
            .map(|e| (f64::from(e.position[0]), f64::from(e.position[2])))
            .collect()
    }

    fn player_exists(&mut self, player: &str) -> bool {
        self.has_known_player(player)
    }

    fn condition(&mut self, class: &str, args: &[Arg]) -> bool {
        match class {
            engine::FIGURE_COUNT => self.count_condition(EntityClass::Figure, args),
            engine::BUILDING_COUNT => self.count_condition(EntityClass::Building, args),
            engine::BUILDING_EXISTS => self.building_exists(args),
            engine::QUEST_STATE => self.quest_state(args),
            engine::PLAYER_HAS_ITEM => self.player_has_item(args),
            engine::DIALOG_STARTED => {
                pair(args).is_some_and(|(player, tag)| self.world.dialogs().started(player, tag))
            }
            engine::DIALOG_STOPPED => {
                pair(args).is_some_and(|(player, tag)| self.world.dialogs().stopped(player, tag))
            }
            engine::DIALOG_SELECTED => {
                let choice = args.get(2).and_then(Arg::as_int).unwrap_or(0);
                pair(args)
                    .is_some_and(|(player, tag)| self.world.dialogs().selected(player, tag, choice))
            }
            engine::HAS_MANA_HEALTH => self.has_mana_health(args),
            engine::FIGURE_HAS_JOB => self.figure_has_job(args),
            engine::LEVER_STATE => self.lever_state(args),
            engine::IN_RECT => self.in_rect(args),
            engine::ANY_FIGURE_IN_CIRCLE => self.any_figure_in_circle(args),
            engine::PLAYER_IN_CIRCLE => self.player_in_circle(args),
            engine::TEAM_IN_CIRCLE => self.team_in_circle(args),
            engine::PLAYER_BUILDING_IN_CIRCLE => self.player_building_in_circle(args),
            engine::HERO_HAS_ITEM => self.hero_has_item(args),
            engine::AVATAR_HAS_ITEM => self.avatar_has_item(args),
            engine::AVATAR_HAS_SKILL => self.avatar_has_skill(args),
            engine::AVATAR_HAS_LEVEL => self.avatar_has_level(args),
            engine::SKILL_POINTS_LEFT => self.skill_points_left(args),
            engine::SPELL_MEMORIZED => self.spell_is_memorized(args),
            engine::IS_FIGHTING => self.is_fighting(args),
            engine::PLAYER_HAS_GOOD => self.player_has_good(args),
            engine::PLAYER_UNIT_EXISTS => self.player_unit_exists(args),
            engine::UNIT_IN_CIRCLE => self.unit_in_circle(args),
            engine::WORKER_HAVE_JOB => self.worker_have_job(args),
            engine::AVATAR_IS_FEMALE => self.avatar_is_female(args),
            engine::BUILDING_ABOUT_TO_BE_BUILT => self.tutorial_build_tool_active(args),
            engine::LOOT_DIALOG_VISIBLE | engine::TUTORIAL_LOOT_DIALOG_VISIBLE => {
                self.loot_dialog_visible()
            }
            engine::TUTORIAL_STATE_SET => self.tutorial_state_is_set(args),
            engine::TUTORIAL_TEXT_ON_SCREEN => self.tutorial_text_on_screen(args),
            engine::TUTORIAL_TEXT_FINISHED => self.tutorial_text_finished(args),
            engine::TUTORIAL_EQUIPMENT_PAGE => self.tutorial_equipment_page(args),
            engine::TUTORIAL_QUESTBOOK_PAGE => self.tutorial_questbook_page(args),
            engine::TUTORIAL_INVENTORY_PAGE => self.tutorial_inventory_page(args),
            engine::TUTORIAL_FIGURE_SELECTED => self.tutorial_figure_selected(args),
            engine::TUTORIAL_UNIT_AMOUNT_SELECTED => self.tutorial_unit_amount_selected(args),
            engine::TUTORIAL_GROUP_UNITS => self.tutorial_group_units(args),
            engine::TUTORIAL_BUILDING_SELECTED => self.tutorial_building_selected(args),
            engine::TUTORIAL_CAMERA_ACTIVE => self.tutorial_camera_active(args),
            engine::VISUAL_TIMER_ACTIVE => self.visual_timer_active(),
            engine::IS_FOLLOWING => self.figure_is_following(args),
            engine::IS_DAYTIME_BETWEEN => self.is_daytime_between(args),
            engine::PLAYER_HAS_MONEY => self.player_has_money(args),
            engine::HAS_HATE => self.has_hate(args),
            _ => {
                self.note("condition", class);
                false
            }
        }
    }

    fn action(&mut self, class: &str, args: &[Arg]) {
        match class {
            engine::SET_QUEST_STATE => self.set_quest_state(args),
            engine::GIVE_ITEM | engine::TAKE_ITEM => {
                let (Some(player), Some(kind), Some(id)) = (
                    args.first().and_then(Arg::as_str),
                    args.get(1).and_then(Arg::as_int),
                    args.get(2).and_then(Arg::as_int),
                ) else {
                    return;
                };
                let amount = args.get(3).and_then(Arg::as_int).unwrap_or(1);
                if !self.has_known_player(player) {
                    return;
                }
                let inventory = self.world.inventory_mut();
                if class == engine::GIVE_ITEM {
                    inventory.give_item(player, kind, id, amount);
                } else {
                    inventory.take_item(player, kind, id, amount);
                }
            }
            engine::TRANSFER_GOOD => {
                let Some(player) = args.first().and_then(Arg::as_str) else {
                    return;
                };
                let resource = args.get(1).and_then(Arg::as_int).unwrap_or(0);
                let amount = args.get(2).and_then(Arg::as_int).unwrap_or(0);
                if self.has_known_player(player) {
                    self.world
                        .inventory_mut()
                        .transfer_good(player, resource, amount);
                }
            }
            engine::TRANSFER_PLAYERKIT => self.transfer_kit(args),
            engine::BEGIN_DIALOG => {
                if let Some((player, tag)) = pair(args) {
                    if self.has_known_player(player) {
                        self.world.dialogs_mut().request_begin(player, tag);
                    }
                }
            }
            engine::DIALOG_REQUEST_END => {
                if let Some((player, tag)) = pair(args) {
                    if self.has_known_player(player) {
                        self.world.dialogs_mut().request_end(player, tag);
                    }
                }
            }
            engine::SET_DIALOG => {
                let Some(tag) = args.first().and_then(Arg::as_str) else {
                    return;
                };
                let kind = args.get(1).and_then(Arg::as_int).unwrap_or(0);
                if dialog_type::SIDE_QUEST == kind || dialog_type::MAIN_QUEST == kind {
                    self.world.dialogs_mut().set_kind(tag, kind);
                } else {
                    self.world.dialogs_mut().set_kind(tag, 0);
                }
            }
            engine::DIALOG_ENABLE => {
                let Some(tag) = args.first().and_then(Arg::as_str) else {
                    return;
                };
                let enabled = args.get(1).and_then(Arg::as_int).unwrap_or(0) != 0;
                self.world.dialogs_mut().set_enabled(tag, enabled);
            }
            engine::PLAY_ANIM => {
                let (Some(tag), Some(file)) = (
                    args.first().and_then(Arg::as_str),
                    args.get(1).and_then(Arg::as_str),
                ) else {
                    return;
                };
                let looped = args.get(2).and_then(Arg::as_int).unwrap_or(0) != 0;
                self.world.script_flags_mut().play_anim(tag, file, looped);
            }
            engine::SET_UNSWAPPABLE => self.set_unswappable(args),
            engine::PORTAL_ENABLE | engine::PORTAL_DISABLE => {
                let Some(tag) = args.first().and_then(Arg::as_str) else {
                    return;
                };
                let enabled = class == engine::PORTAL_ENABLE;
                self.world.script_flags_mut().set_portal(tag, enabled);
                self.world.switch_portals(tag, enabled);
            }
            engine::SWITCH_PLATFORM => {
                if let (Some(player), Some(map), Some(point)) = (
                    args.first().and_then(Arg::as_str).map(resolve_player),
                    args.get(1).and_then(Arg::as_str),
                    args.get(2).and_then(Arg::as_str),
                ) {
                    self.world.request_travel(player, map, point);
                }
            }
            engine::ADD_TRAVEL_STONE => {
                if let (Some(player), Some(tag)) = (
                    args.first().and_then(Arg::as_str).map(resolve_player),
                    args.get(1).and_then(Arg::as_str),
                ) {
                    self.world.claim_travel_stones(player, tag);
                }
            }
            engine::TRAVEL_ENABLE => {
                let enabled = args.first().and_then(Arg::as_int).unwrap_or(0) != 0;
                self.world.script_flags_mut().set_travel(enabled);
            }
            engine::FOW_DISCOVER => self.fow_discover(args),
            engine::HEALTH_MODIFY | engine::HEALTH_MANA_MODIFY => self.health_modify(args),
            engine::PLACE_OBJECT => self.place_object(args),
            engine::CHANGE_OBJECT => self.change_object(args),
            engine::ATTACK => self.attack(args),
            engine::HOLD_POSITION => self.hold_position(args),
            engine::FIGURE_LOOK_AT => self.figure_look_at(args),
            engine::CUTSCENE_BEGIN => self.cutscene_begin(args),
            engine::CUTSCENE_END => self.cutscene_end(),
            engine::CUTSCENE_OUTCRY => self.cutscene_outcry(args),
            engine::SAY => self.say(args),
            engine::CHOICE => self.choice(args),
            engine::SHOW_CHOICES => self.show_choices(),
            engine::ENTITY_ABILITY_ADD => self.entity_ability(args, true),
            engine::ENTITY_ABILITY_REMOVE => self.entity_ability(args, false),
            engine::LEVER_ENABLE => self.lever_enable(args),
            engine::LEVER_SWITCH => self.lever_switch(args),
            engine::GIVE_AVATAR_XP | engine::GIVE_AVATAR_XP_SHORT => self.give_avatar_xp(args),
            engine::SPAWN_NPC | engine::SPAWN_RTS => self.spawn_class(class, args),
            engine::COMMAND_GOTO => self.figure_goto(args),
            engine::HERO_ADD => self.hero_add(args),
            engine::HERO_REMOVE => self.hero_remove(args),
            engine::SPAWN_HERO => self.spawn_hero(args),
            engine::SPAWN_AVATAR => self.spawn_avatar(args),
            engine::TELEPORT => self.teleport(args),
            engine::CHANGE_TEAM => self.change_team(args),
            engine::STOP_JOB => self.stop_job(args),
            engine::CHANGE_PLAYER => self.change_player(args),
            engine::HIDE_WEAPONS => self.hide_weapons(args),
            engine::JOB_TALK => self.job_talk(args),
            engine::RENDER_ONLY => self.render_only(args),
            engine::RENDER_ALL => self.staging.render_only.clear(),
            engine::COMBAT_OFF => {
                let off = args.first().and_then(Arg::as_int).unwrap_or(0) != 0;
                self.world.set_combat_off(off);
            }
            engine::CAMERA_TAKE => self.add_camera_take(args),
            engine::CAMERA_PLAY => self.play_camera_track(),
            engine::CAMERA_CLEAR => self.clear_camera_track(),
            engine::CAMERA_SET => self.set_still_camera(args),
            engine::STOP_STILL_CAMERA => self.stop_still_camera(),
            engine::SET_CAMERA => self.set_tutorial_camera(args),
            engine::SET_CURRENT_TAKE => self.set_current_take(args),
            engine::FIGURE_KILL => self.figure_kill(args),
            engine::FIGURE_CHANGE_UNIT => self.figure_change_unit(args),
            engine::ACTIVATE_CLAN => self.activate_clan(args),
            engine::PLAYER_ADD_BUILDING => self.player_add_building(args),
            engine::PLAYER_ADD_BUILDING_UPGRADE => self.player_add_building_upgrade(args),
            engine::PLAYER_GAME_OVER => self.player_game_over(args),
            engine::VANISH_RTS => self.vanish_rts_change_team(args),
            engine::START_EFFECT => self.start_effect(args),
            engine::STOP_EFFECT => self.stop_effect(args),
            engine::START_SOUND => self.start_sound(args),
            engine::LOOT_ADD => self.loot_add(args),
            engine::LOOT_REMOVE => self.loot_remove(args),
            engine::LOOTABLE_DIRECTLY => self.lootable_directly(args),
            engine::TUTORIAL_SAY => self.tutorial_say(args),
            engine::TUTORIAL_SET_SOLVED => self.tutorial_set_solved(args),
            engine::SET_TUTORIAL_STATE => self.set_tutorial_state(args),
            engine::RESET_TUTORIAL_STATE => self.reset_tutorial_state(args),
            engine::TUTORIAL_SET_MARKER => self.set_tutorial_marker(args),
            engine::TUTORIAL_RESET_MARKER => self.reset_tutorial_marker(),
            engine::START_VISUAL_TIMER => self.start_visual_timer(args),
            engine::STOP_VISUAL_TIMER => self.stop_visual_timer(),
            engine::STOP_SOUND => self.stop_sound(args),
            engine::TELEPORT_BACK => self.teleport_back(args),
            engine::FIGURE_FOLLOW => self.figure_follow(args),
            engine::COMMON_SIGHT => self.common_sight(args),
            engine::MINIMAP_ALERT => self.minimap_alert(args),
            engine::KILL_ALL_RTS => self.kill_all_rts(args),
            engine::ATMO_ZONE_CHANGE => self.atmo_zone_change(args),
            engine::AI_DEACTIVATE_CLAN => self.deactivate_clan(args),
            engine::AI_CLEAR_ENEMY_LIST => self.ai_enemy_list_clear(args),
            engine::AI_ADD_ENEMY => self.ai_enemy_add(args),
            engine::AI_REMOVE_ENEMY => self.ai_enemy_remove(args),
            engine::AI_SET_ATTACK_FREQUENCY => self.ai_attack_frequency_set(args),
            engine::AI_SET_TROUP_SIZE => self.ai_troup_size_set(args),
            engine::AI_SET_MILITARY_OFFENSIVE => self.ai_military_offensive_set(args),
            engine::AI_SET_CONSTRUCTION_OFFENSIVE => self.ai_construction_offensive_set(args),
            engine::AI_SET_LEVEL => self.ai_level_set(args),
            engine::AI_SET_PARAMETER => self.ai_unit_timer_set(args),
            engine::AI_FULL_TECH_TREE => self.ai_tech_tree_give_all(args),
            engine::AI_ADD_TO_TECH_TREE => self.ai_tech_tree_add(args),
            engine::FIGURE_CAST_SPELL => self.figure_cast_spell(args),
            engine::PLAYER_KILL_COUNT => self.player_kill_count_inc(args),
            engine::PLAYER_SUB_MONEY => self.player_sub_money(args),
            engine::WEATHER_SET => self.set_weather(args),
            engine::THIRD_PERSON_LOOK => self.follow_camera_behind(args),
            engine::CLEAR_HATE => self.clear_hate(args),
            engine::FOW_COVER => self.fow_cover(args),
            engine::PLAYER_CHANGE_TEAM => self.player_change_team(args),
            engine::KILL_BUILDING => self.kill_building(args),
            _ => self.note("action", class),
        }
    }

    /// The spawn family (`CScriptActionSpawn*`): `SpawnNPC`/`SpawnRTS` build a figure, the NPC
    /// respawn forms recreate the tag's own record (`SF2-SCRIPT-CMD-SPAWNNPC`). The spawn effect
    /// is a visual (`NoSpawnEffect`) and nothing here plays it.
    fn spawn(&mut self, class: &str, args: &[Arg], _spawn_effect: bool) {
        self.spawn_class(class, args);
    }

    /// `FigureVanish` takes every entity carrying the tag out of the world; a missing tag does
    /// nothing (`SF2-SCRIPT-CMD-FIGUREVANISH`).
    fn vanish(&mut self, tag: &str) {
        self.vanished += self.world.remove_tagged(tag);
    }

    /// `AvatarGoldGive{Player, Gold}` (`CScriptActionPlayerAddMoney`, Execute `0x00A1C5B0` ->
    /// `0x00863980` -> `0x007C8640 [decomp]`): add to the same purse `AvatarHasGold` and
    /// `AvatarGoldTake` read (`SF2-SCRIPT-CMD-MONEY`). A player the map does not have is left
    /// alone, and a negative script number reaches the unsigned store as 0.
    fn give_money(&mut self, player: &str, amount: i32) {
        let player = resolve_player(player);
        if player.is_empty() || !self.has_known_player(player) {
            return;
        }
        self.world
            .give_money(player, u32::try_from(amount).unwrap_or(0));
    }

    /// `DialogBegin` opens the conversation a dialog machine waits for (`SF2-SCRIPT-CMD-SETDIALOG`).
    fn begin_dialog(&mut self, player: &str, tag: &str) {
        if self.has_known_player(player) {
            self.world.dialogs_mut().request_begin(player, tag);
        }
    }

    /// The clip of the line, timed as the engine times it (`SF2-SCRIPT-CMD-CUTSCENESAYTIME`):
    /// the speaker must be a living figure or object of the tag, a figure's clips are looked for
    /// under the male folder first (the world keeps no gender, **open**), and anything missing
    /// takes the default length. While the scene is being skipped the answer is no clip at all
    /// (`SF2-CUT-SKIP`): the line player plays no speech and its hold is released in
    /// [`GameWorld::step`].
    fn speech_seconds(&mut self, text_tag: &str, speaker: &str) -> Option<f32> {
        if self.world.cutscenes().skip() {
            return Some(0.0);
        }
        let clip = self.speech.as_ref().and_then(|files| {
            let class = self.world.living_tagged(speaker).next()?.class;
            let gender = match class {
                EntityClass::Figure => Some("male"),
                EntityClass::Object => None,
                _ => return None,
            };
            let bytes = crate::speech::speech_paths(text_tag, gender)
                .iter()
                .find_map(|path| files(&path.to_ascii_lowercase()))?;
            crate::speech::mp3_seconds(&bytes)
        });
        Some(clip.unwrap_or(crate::speech::NO_CLIP_SECONDS))
    }

    /// `CutsceneSay` records its line for the UI that will play it, with the world step its hold
    /// ends at: the step now running plus the clip and the tail, or that step itself when the skip
    /// word is set (`SF2-CUT-SAY`, `SF2-CUT-SKIP`). Its end is timed by
    /// [`ScriptWorld::speech_seconds`].
    fn cutscene_say(&mut self, text_tag: &str, speaker: &str, text: &str, tail: i32) {
        let skip = self.world.cutscenes().skip();
        let seconds = if skip {
            0.0
        } else {
            self.speech_seconds(text_tag, speaker)
                .unwrap_or(crate::speech::NO_CLIP_SECONDS)
        };
        let hold = if skip {
            0
        } else {
            ((f64::from(seconds) + f64::from(crate::speech::LINE_TAIL_SECONDS)) * 10.0).round()
                as u64
        };
        let now = self.world.tick().saturating_add(1);
        self.world.cutscenes_mut().cutscene_line(
            text_tag,
            speaker,
            text,
            tail,
            now.saturating_add(hold),
        );
    }
}

impl GameWorld {
    /// The app's cutscene skip command (`SF2-CUT-SKIP`): the engine's key stops the current
    /// speech and closes its window, and the line player's skip word makes the rest of the scene
    /// play with no hold. `whole` is the key held long enough to repeat: the word is armed and
    /// every following line fires a step at a time; a single press only ends the line that is
    /// being shown.
    pub fn skip_cutscene(&mut self, main: &mut ScriptMain, whole: bool) {
        if self.world.cutscenes().active().is_none() {
            return;
        }
        self.world.cutscenes_mut().set_skip(whole);
        // The line being shown ends now: its inhibit counter drops to zero, so the "say finished"
        // word the line player set at its start is consumed on the next step. A line behind it in
        // the queue is dropped with it (`src: 0x00642E10 [decomp]`).
        main.say_left = 0;
        main.say_inhibit = 0;
        main.say_queue.clear();
    }
}

/// Two string arguments, the player and the entity tag every dialog class carries
/// (`src: 0x00CDB920 [rtti]`).
fn pair(args: &[Arg]) -> Option<(&str, &str)> {
    Some((
        args.first().and_then(Arg::as_str)?,
        args.get(1).and_then(Arg::as_str)?,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_is_the_human_player_and_other_names_pass_through() {
        assert_eq!(resolve_player("default"), "pl_Human");
        assert_eq!(resolve_player("pl_Untote"), "pl_Untote");
        assert_eq!(resolve_player(""), "");
    }

    #[test]
    fn a_count_is_a_minimum_and_a_missing_amount_is_always_met() {
        assert!(count_at_least(0, 0));
        assert!(count_at_least(3, 3));
        assert!(!count_at_least(2, 3));
        assert!(count_at_least(0, -1));
    }

    #[test]
    fn the_modelled_class_lists_name_every_class_the_batch_answers() {
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionQuestState"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionPlayerHasItem"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionHasManaHealth"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionFigureHasJob"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionScriptTagInRectRange"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSetQuestState"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionPortalDisable"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionHealthModify"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSpawnNPC"));
        assert!(MODELLED_ACTIONS.contains(&"ScriptActionGiveAvatarXP"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionScriptTagIsFighting"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionCommandGoto"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionFigureTeleport"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionCombatTurnOffAll"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionPlayerHasGood"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionPlayerUnitExists"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionTutorialSpellMemorized"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionTutorialFigureIsFollowing"));
        for class in [
            "CScriptConditionIsDaytimeBetween",
            "CScriptConditionPlayerHasMoney",
        ] {
            assert!(MODELLED_CONDITIONS.contains(&class), "{class}");
        }
        assert_eq!(MODELLED_CONDITIONS.len(), 46);
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionScriptTagHasHate"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSpawnHero"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionPlayerSwitchPlatform"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionFigureKill"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionStartSound"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionEntityLootAdd"));
        assert!(MODELLED_CONDITIONS.contains(&"CScriptConditionDialogLootIsVisible"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSetStillCamera"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSetCamera"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSetCurrentTake"));
        assert!(MODELLED_ACTIONS.contains(&"CScriptActionSpawnAvatar"));
        for class in [
            "CScriptActionTeleport2StoredPosition",
            "CScriptActionTeamSetCommonSight",
            "CScriptActionMinimapAlert",
            "CScriptActionFigureFollow",
            "CScriptActionKillAllRTSUnits",
            "CScriptActionAtmoZoneChangeType",
            "CScriptActionAiDeActivateClan",
            "CScriptActionAiClearEnemyList",
            "CScriptActionAiAddEnemy",
            "CScriptActionAiRemoveEnemy",
            "CScriptActionAiSetClanParameterAttackFrequency",
            "CScriptActionAiSetClanParameterTroupsize",
            "CScriptActionAiSetClanParameterMilitaryOffensive",
            "CScriptActionAiSetClanParameterConstructionOffensive",
            "CScriptActionAiSetClanParameterLevel",
            "CScriptActionAiSetClanParameterGeneric",
            "CScriptActionAiFullTechtree",
            "CScriptActionAiAddToTechtree",
            "CScriptActionFigureCastSpell",
            "CScriptActionPlayerKillCountInc",
            "CScriptActionPlayerSubMoney",
            "CScriptActionWeatherSet",
            "CScriptActionThirdPersonFigureLookAtDirection",
            "CScriptActionPlayerAddMoney",
            "CScriptActionPlayerChangeTeam",
            "CScriptActionKillBuilding",
            "CScriptActionFOWCover",
            "CScriptActionClearAllHate",
        ] {
            assert!(MODELLED_ACTIONS.contains(&class), "{class}");
        }
        assert_eq!(MODELLED_ACTIONS.len(), 108);
    }

    #[test]
    fn a_pool_percentage_rounds_half_up_and_an_empty_pool_is_zero() {
        assert_eq!(pool_percent(180.0, 180.0), 100);
        assert_eq!(pool_percent(0.0, 180.0), 0);
        assert_eq!(pool_percent(90.0, 180.0), 50);
        assert_eq!(pool_percent(1.0, 3.0), 33, "33.33 truncates to 33");
        assert_eq!(pool_percent(5.0, 10.0), 50);
        assert_eq!(pool_percent(1.5, 3.0), 50, "50.0");
        // 0.5 rounds up: (2/3)*100 = 66.67 -> 67 and (1/8)*100 = 12.5 -> 13.
        assert_eq!(pool_percent(2.0, 3.0), 67);
        assert_eq!(pool_percent(1.0, 8.0), 13);
        assert_eq!(pool_percent(7.0, 0.0), 0, "an empty pool reads 0 percent");
    }

    #[test]
    fn the_spawn_forms_keep_the_two_argument_orders_apart() {
        // NPC passes the level before the unit id; RTS passes the unit id first
        // (`src: 0x00CE7028/0x00CE7620 [rtti]`, the trace `SpawnNPC('Worker', 12, 303, ...)`
        // against `SpawnRTS('', 96, 5, 'pl_Pact', ...)`).
        let npc = SpawnForm::of(
            "CScriptActionSpawnNPC",
            &[
                Arg::str("Worker"),
                Arg::Int(12),
                Arg::Int(303),
                Arg::Int(222),
                Arg::Int(567),
                Arg::str("tm_Team2"),
            ],
        );
        assert!(npc.is_some(), "the NPC point form");
        let Some(npc) = npc else { return };
        assert_eq!((npc.unit, npc.level), (303, 12));
        assert_eq!(npc.owner, Some((SpawnOwner::Team, "tm_Team2".to_string())));
        assert_eq!(npc.target, WalkTarget::Point([222.0, 567.0]));

        let rts = SpawnForm::of(
            "CScriptActionSpawnRTS",
            &[
                Arg::str(""),
                Arg::Int(96),
                Arg::Int(5),
                Arg::str("pl_Pact"),
                Arg::str("DeSP01"),
            ],
        );
        assert!(rts.is_some(), "the RTS player form");
        let Some(rts) = rts else { return };
        assert_eq!((rts.unit, rts.level), (96, 5));
        assert_eq!(rts.owner, Some((SpawnOwner::Player, "pl_Pact".to_string())));
        assert_eq!(rts.target, WalkTarget::Tag("DeSP01".to_string()));

        // The kit form's own order: (Tag, UnitId, Level, X, Y, Kit).
        let kit = SpawnForm::of(
            "CScriptActionSpawnRTS",
            &[
                Arg::str(""),
                Arg::Int(69),
                Arg::Int(2),
                Arg::Int(511),
                Arg::Int(414),
                Arg::str("pk_Give"),
            ],
        );
        assert!(kit.is_some(), "the kit form");
        let Some(kit) = kit else { return };
        assert_eq!((kit.unit, kit.level), (69, 2));
        assert_eq!(kit.owner, Some((SpawnOwner::Kit, "pk_Give".to_string())));
    }

    #[test]
    fn a_string_second_argument_marks_the_avatar_relative_npc_forms() {
        // (Tag, Player, Level, UnitId, TargetTag, Team) against the point form (Tag, Level,
        // UnitId, X, Y, Team) (`src: 0x00CE7200, 0x00CE72F0 [rtti]`).
        let at = SpawnForm::of(
            "CScriptActionSpawnNPC",
            &[
                Arg::str("a"),
                Arg::str("pl_Human"),
                Arg::Int(-2),
                Arg::Int(303),
                Arg::str("t"),
                Arg::str("tm_Team2"),
            ],
        );
        assert!(at.is_some(), "the entity form");
        let Some(at) = at else { return };
        assert_eq!(at.unit, 303);
        assert_eq!(at.relative_to, Some(("pl_Human".to_string(), -2)));
        assert_eq!(at.target, WalkTarget::Tag("t".to_string()));
        let point = SpawnForm::of(
            "CScriptActionSpawnNPC",
            &[
                Arg::str("a"),
                Arg::str("pl_Human"),
                Arg::Int(4),
                Arg::Int(303),
                Arg::Int(1),
                Arg::Int(2),
                Arg::str("tm_Team2"),
            ],
        );
        assert!(point.is_some(), "the point form");
        let Some(point) = point else { return };
        assert_eq!(point.target, WalkTarget::Point([1.0, 2.0]));
        assert_eq!(
            point.owner,
            Some((SpawnOwner::Team, "tm_Team2".to_string()))
        );
    }
}
