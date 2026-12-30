// SPDX-License-Identifier: GPL-3.0-or-later
//! The scenario script: a line-based text format, one step per line, `#` starts a comment.
//!
//! No serialisation crate is needed (and none is in the lock for RON/TOML): the grammar is a
//! dozen verbs over a handful of target kinds. Every error names its line. The grammar is in
//! `docs/TESTING.md`.

use sf_render::fluid::SeaLook;
use sf_render::LiveKey;
use std::path::PathBuf;

/// Settings of the run, from `set` lines (they apply from the start, wherever they stand).
#[derive(Clone, Debug)]
pub struct Settings {
    /// The window's inner size in physical pixels.
    pub window: (u32, u32),
    /// Borderless fullscreen over the current monitor (`set windowmode borderless`, `set fullscreen
    /// on`): review/demo runs only — a golden capture keeps its exact windowed surface.
    pub fullscreen: bool,
    /// Play the intro movie first (`set intro on`; off by default so the menu comes up at once).
    pub intro: bool,
    /// Start the campaign without clicks (`set autostart on`): for scenarios that begin in game.
    pub autostart: bool,
    /// The multiplayer lobby (MP-01-19): `set mp_host on`, `set mp_join <addr|lan|auto>`,
    /// `set mp_joiner on`, `set mp_port N`, `set mp_map <stem>`, `set mp_seats hhcc`,
    /// `set mp_teams 1,1,2,2`, `set mp_team N`, `set mp_password <text>`, `set mp_chat <text>`.
    pub mp: crate::shell::MpOptions,
    /// Start the prologue instead of Greyfell (`set tutorial on`, UI-01-41): the tutorial map
    /// with the `FT_Tutorial` hero, its abilities and its plan board.
    pub tutorial: bool,
    pub hero: Option<(u16, u16)>,
    /// The hero's spell bar (`set hero_spells 21,2971`), instead of the kit's.
    pub hero_spells: Option<Vec<u16>>,
    pub map: Option<PathBuf>,
    /// Start the full game on this map at once (`set start_map PATH`): the same start
    /// `--start-map` runs from the command line (the editor's Play).
    pub start_map: Option<PathBuf>,
    pub scripts: bool,
    pub art: bool,
    pub border_scroll: bool,
    /// The cloaked map change (CAMPAIGN-01-20 draft): portal approaches pan in to the portal,
    /// freeze under a veil, and pull back out on the new map (`set cloak on`; on by default in the game since round 41, off in a scenario unless it says so -
    /// the review branch keeps every other scenario's between-maps picture).
    pub cloak: bool,
    /// The HD textures setting forced for the run (`set hdtextures on|off`, upscale-r41); unset
    /// reads `Graphic.HdTextures` from the settings file.
    pub hd_textures: Option<bool>,
    /// The HD models setting forced for the run (`set hdmodels on|off`, ASSETS-03-9); unset reads
    /// `Graphic.HDModels` from the settings file.
    pub hd_models: Option<bool>,
    /// The normal-map look forced for the run (`set normalmaps off|shipped|generated`, ours
    /// RENDER-01-90); unset reads `Graphic.NormalMaps` from the settings file.
    pub normal_maps: Option<sf_render::devtweak::NormalMaps>,
    /// The segments the game folder's converted figures are said to have (set figuresegments 3|4,
    /// O5-42): what the settings screen compares Model quality with; unset reads the setup's record.
    pub figure_segments: Option<u32>,
    /// The head the created hero takes (`set avatar_head female|male <n>`): `(female, head)`.
    pub avatar_head: Option<(bool, u16)>,
    /// The sim clock's speed relative to real time (harness only: ticks are unchanged).
    pub speed: f32,
    /// Let the sim's clock drive the sun and the sky (`set daylight run`) instead of the fixed
    /// golden hour every scenario otherwise draws at. A scenario that shows the sun moving needs
    /// it; its captures are not golden (the light map's sweep lands on a frame boundary).
    pub daylight: bool,
    /// Run the HUD's and the dialog layer's partial-repaint self-checks (`set hud_verify on`,
    /// the same as `OPENFORCE_HUD_VERIFY`): a scenario that asserts `hud.mismatches` needs them on
    /// in the suite too, where nobody sets the variable.
    pub hud_verify: bool,
    /// Draw the Modern light (`set lighting modern`) instead of the calibrated one the harness
    /// pins.
    pub modern_light: bool,
    /// Open the window at Lighting Extreme (`set lighting extreme`): its bounced light and
    /// exposure need the linear picture the window chooses when it opens.
    pub extreme_light: bool,
    /// Allow the lighting lab's F11 key (`set devtweak on`, ours, RENDER-01-R37-xlab36-1).
    pub devtweak: bool,
    /// Draw the cautious bloom (`set bloom on`): the window opens on the linear picture.
    pub bloom: bool,
    /// The hour of day (0..24) the run draws the world's light at; `None` uses the golden hour
    /// (10) unless `OPENFORCE_HOUR` says otherwise (`set hour 22`). `M-A L4 vis-l7`.
    pub hour: Option<u8>,
    /// Let the wind's own clock run with the wall clock (`set wallclock on`, RENDER-04) instead
    /// of the pinned golden clock every scenario otherwise draws at: a live wind demo's sway,
    /// gusts and gushes move; its captures are not golden.
    pub wallclock: bool,
    /// A folder of custom campaigns, listed besides the player's (`set campaigns <dir>`).
    pub campaigns: Option<std::path::PathBuf>,
    /// The run's mods root (`set mods <dir>`): the folder that holds `mods.json`, set as
    /// `OPENFORCE_MODS_ROOT` before the boot, so a scenario can point the game at a fixture mod
    /// set instead of the install's own `mods.json` (the `# env` header the suite also accepts).
    pub mods: Option<std::path::PathBuf>,
    /// Join a LAN host when the game boots (`--join-lan <addr:port>`, MODREPO-01-149): the run
    /// opens the LAN join screen and connects to that address.
    pub join_lan: Option<String>,
    /// The whole run's wall-clock limit, seconds.
    pub timeout_s: f32,
    /// The scenario is expected to fail, and why (`set known_failure <text>`): it is reported as a
    /// known failure, and loudly when it starts to pass.
    pub known_failure: Option<String>,
    /// A directory captures are written into as a numbered PNG sequence (`set frame_dir DIR`,
    /// H15's sped-up recording): each `capture` writes `DIR/<n:05>.png` instead of the run
    /// directory, so `ffmpeg -i DIR/%05d.png` encodes the walk. `None` (the default) keeps every
    /// other scenario's named captures.
    pub frame_dir: Option<PathBuf>,
    /// A save fixture (kb-r63c item 1): the run starts from these files instead of the machine's
    /// save folders. `DIR/own/` is copied into the run's save root (the folder `--save-dir`
    /// names), every `*.sav` the root held replaced; `DIR/readonly/` is what the save and load
    /// lists read besides it. The root must lie under `target/`: a fixture run never writes a
    /// player's save folder. A missing folder fails the run.
    pub save_fixture: Option<PathBuf>,
    /// A settings file the run starts from (`set config PATH`, settingsload20): its text is
    /// copied into the run's own settings file before the boot, so a scenario can prove that the
    /// player's rows are in effect (a level, the facial animation, the avatar's auto-attack)
    /// without touching any player's file. The path is the run's (`--config` still wins); a
    /// missing file fails the run rather than silently running the defaults.
    pub config: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            mp: Default::default(),
            join_lan: None,
            window: (1280, 720),
            fullscreen: false,
            intro: false,
            autostart: false,
            tutorial: false,
            hero: None,
            hero_spells: None,
            map: None,
            start_map: None,
            scripts: true,
            art: true,
            border_scroll: false,
            cloak: false,
            hd_textures: None,
            hd_models: None,
            normal_maps: None,
            figure_segments: None,
            avatar_head: None,
            speed: 1.0,
            daylight: false,
            hud_verify: false,
            modern_light: false,
            extreme_light: false,
            devtweak: false,
            bloom: false,
            hour: None,
            wallclock: false,
            campaigns: None,
            mods: None,
            timeout_s: 600.0,
            known_failure: None,
            frame_dir: None,
            save_fixture: None,
            config: None,
        }
    }
}

/// A mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Btn {
    Left,
    Middle,
    Right,
}

/// Who a `nearest` target means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Who {
    /// A live figure of owner 0 (a monster).
    Hostile,
    /// A live enemy whose unit has loot rows (preferring a sure drop): worth a kill.
    Lootable,
    /// A dead figure that still holds loot.
    Corpse,
    /// A live figure of the player other than the hero that is not a worker.
    Ally,
    /// A live figure of another owner who is no enemy of the player (marks-r64: the hover ring
    /// of a neutral).
    Neutral,
    /// A worker of the player.
    Worker,
    /// A plain worker of the player (kind 2), not yet employed at a building (r69 food: one
    /// builder per building).
    FreeWorker,
    /// A live merchant (a unit of the merchant table).
    Merchant,
    /// A rune hero of the player (figure kind 9, HERO-01).
    RuneHero,
    /// A live figure with this npc id (`nearest npc 8784`): the harness' way to follow one
    /// script figure whose slot it cannot know in advance (an `Umspawn` re-creates it).
    Npc(u32),
}

/// Where the pointer goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Target {
    /// Window pixels.
    Px(f32, f32),
    /// The 1024x768 reference canvas, stretched over the window.
    Canvas(f32, f32),
    /// Fractions of the window, 0..1.
    Frac(f32, f32),
    Figure(u16),
    /// The figure a `let` named.
    Var(String),
    Hero,
    Nearest(Who),
    /// The player's n-th summoned creature (a spell's pet, SPELL-01-27): `summon 0`.
    Summon(usize),
    /// A map cell on the ground.
    Cell(u16, u16),
    /// A free-game computer seat's marching wave when it attacks (`computer 0`), else its live
    /// army centroid, else its home cell.
    Computer(usize),
    /// The player's own live army centroid (`army`): the camera target for a close-up of all
    /// trained units.
    Army,
    /// The open ground nearest the middle of the view: a free, passable cell whose pixel is not
    /// under the UI and picks no body (a right click in the world, buildq20).
    Ground,
    /// The nearest monument.
    Monument,
    /// The bindstone the map script's `AddBindPoint` created last (CAMPAIGN-01-17).
    LastBindstone,
    /// A free spot, on screen, where a building of this kind can be placed near the monument.
    Site(u8),
    /// The on-screen tree or stone nearest the middle of the window.
    Resource(String),
    /// The on-screen chest nearest the middle of the window.
    Chest,
    /// The nearest building of the player, of kind `n` when given.
    Building(Option<u8>),
    /// The middle of the screen rectangle the building's drawn body covers (`building_body`):
    /// where a player clicks "the building", not its anchor cell on the ground.
    BuildingBody(Option<u8>),
    /// A button of the menu or creation screen, by its action's name (`StartCampaign`, `Accept`).
    Button(String),
    /// A HUD button (`Command(0)`, `Inventory`, `Avatar`...).
    Hud(String),
    /// The race-group quick-select button `n`.
    Group(usize),
    /// The hero quick-select slot `n`.
    HeroSlot(usize),
    /// A button of the RTS command row, by its action (`QueueWorker`, `Place(4)`).
    Rts(String),
    /// A plan's button in the global build menu, by building type (UI-01-52).
    BuildMenu(u8),
    /// A race button of the global build menu, by engine race 1..=6 (polish12 hud12 f).
    BuildRace(u8),
    /// A place of the global build menu's queue row, by queue order (bqueue21).
    BuildQueue(usize),
    /// Part of the loot window: `slot N`, `all`, `close`.
    Loot(String),
    /// Part of the merchant window: `stack buy N`, `stack sell N` (the N-th cell of the side's
    /// current page), `button`, `close`, `tab buy N`, `tab sell N`, `arrow more`, `arrow less`.
    Trade(String),
    /// A control of the options dialog (main menu or game): `menu N`, `mode N`, `row N`, `entry N`,
    /// `slider N F` (the slider of row N at fraction F of its track), `accept`, `back`, `reset`,
    /// `expand`, `ok`, `cancel`.
    Options(String),
    /// A control of the save/load window: `ok`, `back`, `delete`, `name`, `row N`, `list`.
    Saveload(String),
    /// Part of the character window: `page NAME` (a page toggle: `runeboard`, `equipment`...),
    /// `bag N` (cell N of the item container), `rune hero N` / `rune worker N` (a rune board
    /// place, HERO-01-01).
    Charwin(String),
    /// `body T` (a figure target): the pixel at the middle of the figure's drawn body,
    /// **without** asking the pick whether a click there names it (TST-14 stays on every plain
    /// figure target). For a step whose point is that the pick names nothing there - an emptied
    /// corpse under the pointer, a figure beyond the pick's reach - and which must assert that
    /// outcome itself.
    Body(Box<Target>),
    /// Another target shifted by window pixels: `T at dx,dy` (the grace-box proof clicks near,
    /// not on, a figure).
    At(Box<Target>, f32, f32),
}

/// A comparison of a snapshot value.
#[derive(Clone, Debug, PartialEq)]
pub struct Cond {
    pub path: String,
    pub cmp: Cmp,
    pub value: serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmp {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    /// A list or a string that does not hold the value; anything else fails, as a value that
    /// is not there does.
    Lacks,
}

impl Cmp {
    fn parse(s: &str) -> Option<Cmp> {
        Some(match s {
            "==" | "=" => Cmp::Eq,
            "!=" => Cmp::Ne,
            "<" => Cmp::Lt,
            "<=" => Cmp::Le,
            ">" => Cmp::Gt,
            ">=" => Cmp::Ge,
            "contains" => Cmp::Contains,
            "lacks" => Cmp::Lacks,
            _ => return None,
        })
    }
}

/// Whose face a face setup looks at (face2-ingame): a figure slot (0 = the avatar) or the
/// first figure of a unit type.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FaceTarget {
    Figure(u16),
    Unit(u16),
}

/// Fixtures: a state the scenario needs that no click should have to build.
#[derive(Clone, Debug, PartialEq)]
pub enum Setup {
    /// Stand the hero some cells (3 unless `at N` says more) from a target figure, as the smoke
    /// runs do.
    HeroBeside(Target, u32),
    /// Stand the hero on the free cell in direction `1` (0..=7, FIG-JOB-12) from a target
    /// figure: a blow then comes from that side, so a scenario can kill from chosen sides.
    HeroSide(Target, u8),
    /// `race T N`: give a figure the engine race `N` (1 human .. 6 dark elf), so a fixture worker
    /// can serve another race's building (RTS-01-35: a worker never works at a foreign race's).
    Race(Target, u8),
    /// Stand the hero on the free cell nearest to this one.
    HeroAt(u16, u16),
    /// The avatar's local teleport command (0xFF8, the bind-point travel's): raises event 0x33.
    Teleport(u16, u16),
    /// Leave a monster one point of life.
    OneHit(Target),
    /// `slay UNIT`: one blow of the hero's kills every living figure of the unit, through the
    /// sim's own damage path (a harness fixture: many deaths at one tick, FIG-JOB-60).
    Slay(u16),
    /// `spar UNIT UNIT`: the living figures of the two units fight each other by the game's own
    /// attack order, each its nearest opponent, with so much life that nobody falls (a harness
    /// fixture: the blows of a pair of figure libraries side by side, FIG-JOB-T4).
    Spar(u16, u16),
    /// `act UNIT JOB TICKS [GOOD]`: every living figure of the unit is in the sim job for so many
    /// ticks, carrying the good (a harness fixture for the look of a job no order leads to).
    Act(u16, u16, u16, u8),
    /// `vanish UNIT`: take every living figure of the unit out of the world (the script vanish,
    /// no blood or corpse); a capture fixture for leaving the prints of a walk alone in the
    /// picture.
    Vanish(u16),
    /// `talking UNIT on|off`: every living figure of the unit carries the flag of a speaking
    /// figure (IS_TALKING), as the script command `TalkAnimPlay` sets it.
    Talking(u16, bool),
    /// `variety on|off`: the Graphics page's More varied figures row (IMPROVE-C2). Drawing only.
    Variety(bool),
    /// `ragdolls on|off`: the Graphics page's Ragdolls row (H9). Drawing only.
    Ragdolls(bool),
    /// `corpse_loot TARGET ITEM...`: a dead figure's loot store holds exactly these items (a
    /// harness fixture: the drop roll is random, LOOT-01-2).
    CorpseLoot(Target, Vec<u16>),
    /// Take `n` points off a figure's life, leaving at least one (`damage T N`), so a scenario
    /// can put a figure in a band (the retreat's 15 %/25 %/40 %) without killing it.
    Damage(Target, u16),
    /// `provoke ATTACKER TARGET`: the attacker wakes the target's defence without hurting it.
    Provoke(Target, Target),
    /// Set a figure's retreat counter (`retreat_counter T N`, record +17, AI-01-20): the number
    /// of friends that fell back beside it. A scenario can thus force the `RetreatFollow` rolls.
    RetreatCounter(Target, u8),
    /// `rng A B C`: the world's one random stream goes to the state (a, b, c) (CORE-01-11). A
    /// scenario whose picture depends on draws (a map entered again lets cut trees grow back at
    /// random, RTS-01-16) pins them here, so a change elsewhere in the sim cannot move the picture.
    Rng(u16, u16, u16),
    /// Give the hero mana for several casts.
    Mana(i32),
    /// Give the figure `T` mana for several casts (`mana_for T N`, the spells_r62 hero).
    ManaFor(Target, i32),
    /// Select the hero and the N nearest living figures (a box drag takes only the player's own
    /// figures, and the start has just the hero).
    SelectNearby(u32),
    /// Leave the hero alone in fights (the VIP flag, the engine's `SetNoFightFlagTrue/False`,
    /// `CGdsFigureSetVIP` 0x008D3B70 -> the SetVIP command 0x006FCF14, flag 0x10000000), so a
    /// scenario that casts at monsters is not cut short by the hero's death. `setup vip off`
    /// clears it again; without a word the setup sets it, as it always did.
    Vip(bool),
    /// Keep every figure of the player's side out of fights for the rest of the run (the VIP flag
    /// on each of them, kept on for figures that appear later). A harness fixture for scenarios
    /// that test the economy, buildings or the UI: a roaming monster raid used to kill the
    /// workers mid-run. The AI's rules are unchanged; only these figures are not hunted.
    Peace,
    /// `setup team OWNER TEAM`: write a player's clan byte (the lobby's seat table, MP-02-01).
    /// It is the byte the body colour reads (RTS-01-139): team 0 `_cold`, 1 `_warm`, 2 `_warm2`,
    /// 3 `_cold2`. A figure already dressed keeps its body.
    Team(u16, u8),
    /// `setup worker OWNER RACE X Y`: a free worker of a player, the monument's production figure
    /// (`World::place_free_worker`), on the free standing cell nearest X, Y. A harness fixture for
    /// the owner-colour scenario (RTS-01-139); the engine makes a worker the same way.
    Worker(u16, u8, u16, u16),
    /// Stop the hero: drop the order and the Shift queue and stand (the engine's `Stop{NpcId}`
    /// on the avatar, 0xFCC; a resumed manual fight of COMBAT-01-14 ends too).
    Stop,
    /// Take the hostile figures near a target out of the world (the engine's script vanish), so a
    /// scenario whose loot gate needs "no enemy within 13" (LOOT-01) is not left waiting for a
    /// roaming pack that the fixed clock keeps in place. A harness fixture; logged with its count.
    Clear(Target),
    /// Take the player's own workers out of the world, so the next race of a review builds alone.
    ClearWorkers,
    /// Keep every figure that is not the player's out of the world for the rest of the run: the map's
    /// script brings its villagers back, and they strike a dark race's sites (RACE-01-10 bit 5).
    Alone,
    /// Place a building of this kind for the hero's player at a cell, its cost given (a building
    /// that appears after the load, for the walking scenarios). `for OWNER` places it for that
    /// owner instead (`for 0` stands in for another side's building).
    Building(u8, u16, u16, bool, Option<u16>),
    /// `setup work KIND`: every building of the kind shows it is worked (the record's working
    /// flag, the chimney smoke's trigger, r59).
    Work(u8),
    /// `setup building_damage KIND PERCENT`: every building of the kind stands at PERCENT damage (over 25
    /// the engine burns it, r59).
    BuildingDamage(u8, u8),
    /// `setup fell KIND`: the owner's own order to tear down every building of the kind
    /// (`Command::DestroyBuilding`), so a scenario sees it fall without a squad.
    Fell(u8),
    /// The owner's figures attack a standing building of a kind (`order_attack OWNER building
    /// KIND [at X Y] [figures T ...]`): the command 0xFB8's kind-2 order (COMBAT-01-14), driven
    /// from outside for the other side. Without `at` the lowest-index standing building of the
    /// kind is taken, with it the one nearest that cell; without `figures` the owner's live
    /// figure nearest the building attacks, with it exactly the figures the targets name (an
    /// `order_attack` with several attackers is what the collapse scenarios' firing squad needs).
    OrderAttack(u16, u8, Option<(u16, u16)>, Vec<Target>),
    /// `claim OBJECT for OWNER`: the owner holds the monument or bindstone
    /// outright (`World::grant_monument`, the fixture's stand-in for a claim).
    Claim(u16, u16),
    /// `release OBJECT for OWNER`: the holder gives the monument or bindstone up
    /// (`World::release_monument`, the fixture's stand-in for the release button; UI-01-118).
    Release(u16, u16),
    /// `bindstone OBJECT for OWNER`: the owner binds to the bindstone (`World::bind_stone`,
    /// command 0x1F95): it becomes their active bind point, and a stone nobody holds is theirs.
    Bindstone(u16, u16),
    /// `monument_hit OBJECT AMOUNT`: a blow of AMOUNT lands on the monument or bindstone, through
    /// the sim's own blow handler (`World::damage_monument`, 0x006B7D70 -> 0x00754CB0), so its
    /// power falls, its `MonumentHit` event fires and - over a quarter of the maximum - the flame
    /// shows (RTS-01-66). A harness fixture: a siege without an army.
    MonumentHit(u16, u16),
    /// The slot's owner queues `n` workers at it (`queue OBJECT N`).
    QueueSlot(u16, u16),
    /// Send the player's workers across their centre, each to the mirrored cell, so that their
    /// paths cross (the crowd scenario).
    Cross,
    /// Mark the cells within `n` of the hero explored (0: the whole map), as a script's
    /// `RevealUnExplored` does, so the minimap has terrain to show.
    Reveal(u16),
    /// `fog off`: switch the fog of war off for the run (every cell visible, as the developer
    /// menu's Fog row does), so a guard scene's probes see every script effect regardless of the
    /// player's sight (RENDER-01-79). A harness fixture.
    FogOff,
    /// `script_reveal X Y RANGE`: the **script host** fires `RevealUnExplored{X,Y,Range}` (the
    /// client message 0x1F9C, GdsActions.lua -> `CGdsRevealUnExplored`, FOG-01). Unlike
    /// [`Setup::Reveal`] (which calls the UI path directly), this goes through the pump's
    /// `ScriptOut::Reveal`, which the app applies in `route_script_outputs`.
    ScriptReveal(u16, u16, u16),
    /// `minimap_alert X Y TYPE`: the script's `SetMinimapAlert{X,Y,Type}` (0x1FB7, UI-01-54):
    /// the ring with the engine's type colour and behaviour (kind 8 has its own square).
    MinimapAlert(u16, u16, u32),
    /// Give the player `n` of a good (`wood`, `stone`, `iron`, `food`), so a scenario about a
    /// building does not have to gather its cost first.
    /// stock GOOD N [dark]: the goods on the light bank, or the dark one with dark (a race
    /// of the dark side, a mod race included: RACE-NEW's bank rule).
    Stock(String, u32, usize),
    /// Set a global script flag from outside the map (`flag NAME on|off`): the variable
    /// `SetGlobalFlagTrue{Name = "NAME"}` writes (`gfNAME`, CAMPAIGN-CHAIN), so a scenario can
    /// set a campaign flag on one map and read it on the next. A harness fixture.
    Flag(String, bool),
    /// `variable NAME on|off`: set a global script variable by its **exact** name, with no
    /// helper prefix - unlike [`Setup::Flag`], which writes `gf<NAME>` as
    /// `SetGlobalFlagTrue{Name = "NAME"}` does (CreateGlobalFlagName). For raw variables only; a
    /// carry flag such as `g_nP201_PhoenixSteinSpieler` is set with `flag` (its variable is
    /// `gfg_nP201_PhoenixSteinSpieler`, CUTSCENE-01-14). A harness fixture.
    Variable(String, bool),
    /// `player_flag NAME on|off`: the active player's `pf<NAME>` (`SetPlayerFlagTrue`'s variable,
    /// CreatePlayerFlagName; `IsPlayerFlagTrue` reads the player scope, not the global one).
    PlayerFlag(String, bool),
    /// `strike NPC <npc_id>`: deal a killing blow (0x7FFF) to the live figure whose npc id is
    /// given, through `World::deal_damage` - death, kill credit and the scripts' death
    /// conditions run as usual (the walker's smite, CAMPAIGN-WALK-02). When no live figure has
    /// that npc id the step succeeds with a note (a script's spawned figure appears on its own
    /// poll; a scenario waits and strikes again). A harness fixture.
    StrikeNpc(u32),
    /// `select_monument OBJECT`: select the monument or bindstone as a click on it does (the
    /// HUD's monument panel and `CGdsIsMonumentSelected`'s state). A harness fixture.
    SelectMonument(u16),
    /// `select_building KIND`: select the player's first complete building of that kind, as a
    /// click on it does (`CGdsIsBuildingSelected`'s state). A harness fixture.
    SelectBuilding(u8),
    /// `army_level LEVEL`: buy the player's army levels up to LEVEL with food, through the
    /// engine's own purchase (`World::buy_army_level`), so `CGdsIsUnitLimit` sees the raised cap.
    ArmyLevel(u8),
    /// `counter NAME VALUE`: set the script's global counter `gcNAME` (the `CGdsDbVariable`
    /// condition's store) by running `CGdsDbVariableSet` in a one-shot state machine, as the
    /// scripts' `IncreaseGlobalCounter` action does. A harness fixture.
    Counter(String, u16),
    /// `points STAT ABILITY`: the hero's unspent attribute and ability points as given - a walk
    /// that has the points already spent (`CGdsAdvancementLookUp` asks for none left). A harness
    /// fixture.
    Points(u16, u16),
    /// `memory ITEM ...`: put these items into the hero's spell memory, the store
    /// `CGdsIsSpellMemorized` reads. A harness fixture.
    Memory(Vec<u16>),
    /// `queue_unit OBJECT UNIT N`: queue N army units of the id at the monument through the
    /// engine's own production (`World::queue_production`, `ProductionItem::Unit`), cost and
    /// requirements as for a click on the recruitment page.
    QueueUnit(u16, u16, u16),
    /// `producers N`: N production workers in every category of the player's race, the counts an
    /// army unit's goods need before it can be produced (the walk stands buildings up without
    /// staffing them). A harness fixture.
    Producers(u8),
    /// `learn_upgrade ID`: the hero's player holds the building upgrade as learned (list flag 1,
    /// `World::has_upgrade`), as if its research had finished; units ordered afterwards are the
    /// upgraded ones (RTS-01-37 r46). A harness fixture.
    LearnUpgrade(u16),
    /// `object X Y KIND [ANGLE]`: the map object on the cell becomes `KIND`, as the script
    /// action `ChangeObject` does (SCRIPT-02-06): the footprint, the path bits and the sectors
    /// are restamped and the drawn node follows. A gate's own column of the table is what the
    /// scripts change, so this stands in for the script command when a scenario cannot reach
    /// the trigger (the harness fixture of the gate scenarios).
    Object(u16, u16, u16, Option<u16>),
    /// `empty_chest X Y`: take every item out of the chest on the cell through the loot window's
    /// own transfer (`chest_give`'s replacement + the loot store), leaving it open — the state
    /// its lid answers (SCRIPT-02-13). A harness fixture for the lid's animation.
    EmptyChest(u16, u16),
    /// `cold_empty_chest X Y`: the chest reads empty but was never seen holding loot — a chest
    /// whose table rolled nothing at load. Its lid must stay shut (SCRIPT-02-13).
    ColdEmptyChest(u16, u16),
    /// `scenery_building KIND X Y [ANGLE]`: draw a completed building of an install type the map
    /// does not place (and the player's build catalog may not offer), for the frame proof of a
    /// moving part (RENDER-01-31). A harness fixture: the building enters the world and the scene.
    /// `ANGLE` is the node angle in degrees, as a player's placement gives it (round 48: a posed
    /// object at a non-zero angle must sit where its static mesh does).
    SceneryBuilding(u8, u16, u16, u16),
    /// `deposit KIND X Y [AMOUNT]`: stand a resource object (a fish deposit `0x700`, a stone, an
    /// ore vein) on a cell the map does not carry one at, for an economy scenario on a map without
    /// that harvest (Greyfell has no fish). A harness fixture: the object enters the world's
    /// resource table with the catalog's own amount. RTS-01-23..-30.
    Deposit(u16, u16, u16, Option<u16>),
    /// Grow the farm fields sown so far to ripeness (size 75, RTS-01-23), so a scenario about the
    /// harvest need not wait the 74 minutes of growth.
    RipeFields,
    /// `setup notice <line>`: put a line on the HUD's message row, colour codes and all
    /// (`%cRRGGBB`..`%d`), for the lines only a game of several players posts.
    Notice(String),
    /// `clock_watch`: start the effect clock's rewind observation afresh
    /// (`render.effects.clock_back_max`, TST-07) - a scenario resets it after the cloak's known
    /// hand-over and then watches the visible stretch for a rewind. A harness fixture.
    ClockWatch,
    /// Set the hero's purse to this many copper.
    Copper(u32),
    /// Award the hero this much experience (the kill path's own award, levels included).
    Xp(u32),
    /// Put `n` of an item in the hero's backpack.
    Give(u16, u16),
    /// Put a spell scroll into the hero's backpack on the lowest free slot of its page (what
    /// the engine's add by category does, SAVE-01-T4), for the spell book scenario.
    Scroll(u16),
    /// Put an item on the hero in an equipment slot (stat words, set effect and all).
    Wear(u8, u16),
    /// Wear an item on the hero summoned from a rune-board place (the portrait scenarios:
    /// the outfit change rebuilds the hero's live model).
    WearHero(u8, u8, u16),
    /// Put a rune (an item of chunk 2003 type 2) into the hero player's rune page (`0x10`), as a
    /// rune found in the world would be (HERO-01).
    Rune(u16),
    /// `item ITEM [N]`: N (default 1) plain items into the hero player's bag, on the page the
    /// item table gives them (a plan item on the plans page, 0x19).
    Item(u16, u16),
    /// Set the avatar's level (the rune board opens hero places by it, HERO-01-01).
    HeroLevel(u8),
    AbilityPoints(u16),
    /// Give the first board hero's record the ability line `(school, specialisation, level)` in
    /// its third slot (the record's own table, which the equip check reads).
    HeroAbility(u8, u8, u8),
    /// `setup avatar_ability SCHOOL SPEC LEVEL`: the avatar owns the ability at that level
    /// (what a spell scroll's requirement is checked against).
    AvatarAbility(u8, u8, u8),
    /// `setup script_action ACTION`: one script action (`QuestBegin{QuestId=1}`) run by a private
    /// state machine, as the headless script tests run it; it fires on the next pumps.
    ScriptAction(String),
    /// Put a ranged weapon (an item id; 1402 is the hunters' bow) into the hero's second hand, so
    /// it shoots (COMBAT-01-09).
    Bow(u16),
    /// Put an item into one of the hero's equipment slots (`equip SLOT ITEM`; 1 the right hand),
    /// so the scene dresses the hero with it - a staff whose equipment object carries an effect
    /// (lights21).
    Equip(u8, u16),
    /// Create `count` figures of a unit for `owner` on the free cells nearest to a cell
    /// (`unit x y owner [count]`; owner 0 is a monster).
    Spawn(u16, u16, u16, u16, u16),
    /// Whether the session is a free game or multiplayer (`on|off`, AI-01-27). The campaign is
    /// off and always conventional.
    FreeGame(bool),
    /// A computer player of the free game (`owner race x y easy|medium|hard|extreme`, AI-02,
    /// H14): a default avatar at the cell with the starter plan board, played by `sf-ai`
    /// through the player's commands, seeing only its own fog.
    Computer(u16, u8, u16, u16, sf_ai::Difficulty),
    /// The honest campaign player (H15): an `sf-ai` seat for the hero's own owner that plays the
    /// campaign avatar through the player's commands (walks, fights with its spells, claims,
    /// builds, summons rune heroes), seeing only its own fog. The map's scripts still run; the
    /// player does not follow the quest chain. A windowed demonstration of the non-cheating
    /// player (`aiwalk_greyfell.scn`).
    AiWalk(sf_ai::Difficulty),
    /// The camera follows the hero (H15's recording): the standard camera keeps its angle and
    /// distance and tracks the moving avatar, so a sped-up run is watchable.
    Follow(bool),
    /// Select the player's figures other than the hero (the units a `spawn` made for it).
    SelectOwn,
    /// Select the player's live army figures (trained units, no workers or hero).
    SelectArmy,
    /// Select the player's live army figure of one unit id (a single-selection detail view).
    SelectUnit(u16),
    /// Select every player's live army figure of one unit id (a group of one kind, for the
    /// group-button steps that press Ctrl + n on a whole spawned squad).
    SelectUnits(u16),
    /// Select the player's hero (the harness's stand-in for the click a player makes before
    /// giving the avatar an order; the game itself starts with nothing selected, INPUT-01-22).
    SelectHero,
    /// Jump the camera onto the hero at once (no pan: nothing the player does can stop it).
    CentreCamera,
    /// `setup memorise SPELL...`: the avatar's memory holds a spell item of each listed spell, in
    /// slot order (a fixture for the spell bars' per-target lists, QUICKSPELL-01).
    Memorise(Vec<u16>),
    /// `setup party PLACE <target> SPELL...`: the figure becomes the summoned hero of party place
    /// PLACE (0..4) with the listed spells in its memory (a fixture for the per-hero quick bar).
    Party {
        place: u8,
        figure: Target,
        spells: Vec<u16>,
    },
    /// Mark a figure as an enemy scout (the AI's bit 0x40): it reports the player figures it
    /// sees without aggroing (AI-01-11, UI-01-54).
    Scout(Target),
    /// Keep a spawned figure out of the strategy AI and standing where it is: the no-clan byte
    /// 100 (AI-01-03, no strategy), so a harness dummy stays put instead of taking its race
    /// clan's idle activity. A harness fixture for scenes whose spawned target must not wander.
    NoAi(Target),
    /// Apply a lasting spell of the install to a figure (`spell SPELL TARGET`), as a cast would:
    /// the detail view's portrait status icons are tested with it (UI-01-81). A harness fixture.
    Spell(u16, Target),
    /// Read the settings file again, as a new start would (the options persist across a restart).
    ReloadSettings,
    /// Facial animation like the options row (render only): `off` 0, `on`/`basic` 1 (FACE-01),
    /// `full` 2 (FACE-02 head assets).
    Facial(u8),
    /// Hold the avatar's face at a mouth opening and a lid closure (0..1), or None to let
    /// the pose speak again (faceF1-r41, for the review captures).
    FaceForce(Option<(f32, f32)>),
    /// Hold a head asset's shapes by name (`face_force jawOpen 1 eyeBlink_L 1`) on the figure the
    /// capture camera looks at (face2-ingame); empty lets them go.
    FaceShapes(Vec<(String, f32)>),
    /// A capture camera in front of a figure's face (faceF1-r41): the avatar (0) or figure N,
    /// or `unit <id>` (the first figure of that unit type), at a distance in metres; None gives
    /// the game's camera back.
    FaceView(Option<(FaceTarget, f32, f32, f32)>),
    /// The figure the capture camera looks at speaks a speech clip by tag, with its voice
    /// (face2-ingame: `face_say csa228rohen_007`).
    FaceSay(String),
    /// Ask for (or release) a figure's modelled head like a script's `SFSF.Face.ModelledHead`
    /// (FACE-02-36): `face_head <figure, 0 = the avatar> [on|off]` or
    /// `face_head unit <id> [on|off]` (the first figure of that unit type).
    FaceHead(FaceTarget, bool),
    /// Damage the hero (or `kill TARGET`: that figure) fatally through the game's own death path
    /// (the respawn scenario, CAMPAIGN-01-16; a selected rune hero's death, O5-10).
    Kill(Option<Target>),
    /// Run the script action `AddBindPoint{X,Y}`'s sim path (CAMPAIGN-01-17): spawn a bindstone
    /// through the same handler the script output reaches, then leave claiming it to the clicks.
    BindPoint(u16, u16),
    /// Append a bind point of the played map to the player's list (harness only; round 31 uses it
    /// to give the travel window more rows than it shows).
    Bind(u16, u16),
    /// Mark every cell of the rectangle x0 y0 x1 y1 (inclusive) blocked, the way a placed building or a
    /// fence run blocks ground (r68, the wide-obstacle walk scenario).
    Block(u16, u16, u16, u16),
    /// `hud_sweep`: run the HUD's pointer sweep at the run's window size - the pointer over the
    /// whole window through the notice, the open inventory, the hovered quest book, a monument
    /// window and a running dialog, every kept picture compared with a full repaint. The result
    /// is the probe path `hud.sweep`, so a scenario gates on it (`mismatches == 0`). A harness
    /// fixture; the sweep puts the HUD back as it found it.
    HudSweep,
    /// A final cutscene's `EndGame` action (command 0x1FC0, PLAY-01-12): the shell plays the
    /// slot's extro and returns to the menu. No shipped final cutscene is reachable in a
    /// scenario, so the fixture raises what the script output would.
    EndGame,
    /// The human player's side is wiped out (every figure dead, no monument held): a free game
    /// ends as lost and opens its statistics (the engine's defeat test).
    Defeat,
    /// Every hostile figure and monument is taken out of the world (the script vanish): the free
    /// game's win test (`0x0096797A`) then fires. A harness fixture for UIG-08's end screen.
    Win,
    /// `tutorial_state N` (r68 script-r68): the tutorial's chain machine (`_NPC_3358`,
    /// `n3358.lua`) stands in `Tutorial#N` as if the transition into it had just fired, with the
    /// world the states before it leave behind for the stretch that follows (the harness's own
    /// list: the gates they open, the items they hand over, the avatar where they end). A
    /// fixture to test a late stretch of the chain on its own.
    TutorialState(u32),
    /// `setup script_event FILE`: run a small event script of the harness's own (Lua 4.0, an NPC
    /// script's form) in the running map's script host, so a scenario can play a script action no
    /// shipped map reaches in reasonable time. `FILE` is relative to the repository root, like the
    /// other fixtures.
    ScriptEvent(PathBuf),
    /// `setup pending_update TAG`: a pending-update marker as the background check writes it,
    /// into the run's own temporary folder (`updates/pending.json`), so the menu banner and its
    /// buttons can be exercised without the network or the player's install (owner 2026-11-28).
    PendingUpdate(String),
    /// `setup pending_automatic on|off`: the launcher's automatic-update setting as a real start
    /// reads it from the install's `openforce.cfg`, for the banner's sentence (`SETUP-01-18-3`).
    PendingAutomatic(bool),
    /// `setup mods_hotadd <fixture dir>`: copy a campaign mod fixture into the mods folder, bump
    /// `state.json`'s serial and run the game's own hot-add classification (MODREPO-01-121).
    ModsHotAdd(PathBuf),
    /// `setup mods_hotadd_cleanup <fixture dir>`: remove the copied campaign fixture and reset
    /// the fixture mods root so the scenario can run again from a clean state.
    ModsHotAddCleanup(PathBuf),
    /// `setup lan_mismatch <fixture ModList>`: open the LAN mod warning screen from a fixture
    /// host ModList (owner 2026-12-20; MODREPO-01-141).
    LanMismatch(PathBuf),
    /// `setup lan_fake_host <port>`: an in-process fake LAN host for `join_lan_arg`
    /// (MODREPO-01-149): answers the joiner's `Discover` with an `Announce` and its `Hello`
    /// with `Welcome` + `Lobby` over loopback UDP.
    LanFakeHost(u16),
    /// `setup lan_games <n>`: `n` made-up games as a LAN search's answer in the open browser
    /// (`lan_browser173`, UI-01-292).
    LanGames(usize),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Wait {
    Frames(u32),
    Ticks(u64),
    Seconds(f32),
    /// `wait 8w`: wall-clock seconds whatever the run's clock (a movie plays on real time, the
    /// fixed clock's frames run faster than that).
    Wall(f32),
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// `handover` (`docs/TESTING.md`): the script stops driving and the player takes the window.
    HandOver,
    Wait(Wait),
    WaitUntil(Cond, f32),
    /// `wait_until ... unless <cond>` (mpfix26): the same poll, but a run fails at once when the
    /// `unless` condition holds - a host must not wait out its tick budget while the peer it
    /// waits for has already exited.
    WaitUntilUnless(Cond, f32, Cond),
    Move(Target),
    Click(Btn, Target),
    Double(Target),
    Down(Btn),
    Up(Btn),
    Drag(Btn, Target, Target),
    Wheel(f32),
    /// Scroll the view with the arrow keys until the target is in the middle of the window.
    PanTo(Target),
    /// `devmenu row TEXT`: press Down in the developer menu until its chosen row contains
    /// `TEXT` (case-insensitive), and fail when no row does within one turn of the menu.
    /// Scenarios reach a named row by its label, not by a count of Down presses: the row a
    /// count lands on moves whenever a row is inserted above it.
    DevMenuRow(String),
    /// Change the sim clock's speed from here on.
    Speed(f32),
    /// Give the run's window another size, device pixels (PERF-01-R27-perf207-7).
    Window(u32, u32),
    /// Pin the clock the water and the clouds move by, seconds (a render capture that has to
    /// show the clouds moving).
    Clock(f32),
    /// The sea's look (ours, RENDER-01-26: the wild-sea study): `calm|swell|magic|flash` and
    /// the lightning's strength 0..1.
    Sea(SeaLook, f32),
    /// Force the weather kind (RENDER-03, ours; the review lane): `weather clear|overcast|
    /// rain|storm|snow|fog [seconds [transition]]`. The change blends over its ramp while the
    /// run goes on, or snaps when the transition is below 1 (0x00879330's third argument);
    /// the hold (default: for the run) expires back to the map's own machine.
    Weather(sf_render::weather::WeatherKind, Option<f32>, Option<f32>),
    /// `weather sim`: the run draws the weather the world's scheduler names (its rolls and what a
    /// script activates, WORLD-01-03), where a scenario otherwise holds clear weather. Say it before
    /// the game starts: a kind already held keeps its hold.
    WeatherSim,
    /// The map's wind (RENDER-04): direction degrees from renderer +x (rising towards +z, so 90
    /// blows towards +z), speed in world units per second, gustiness 0..1. A harness fixture
    /// over the weather machine's own wind; it stands until the run ends.
    Wind(f32, f32, f32),
    /// `wind off`: drop the wind override; the environment director's own wind (the kind's
    /// blend and the storm front, RENDER-03-18) stands again.
    WindOff,
    /// The map's wind schedule pinned for the review (RENDER-04 §12, ours): `wind_schedule
    /// DRIFT GUST` sets the drift's share and the gust's share (0..1 each); `wind_schedule off`
    /// gives the map's own seeded schedule back.
    WindSchedule(f32, f32),
    /// `wind_schedule off`.
    WindScheduleOff,
    /// The dev menu's weather pin (RENDER-03-18's top priority): `devweather KIND|off`. It beats
    /// a `weather` step, which takes back over when the pin lets go.
    DevWeather(Option<sf_render::weather::WeatherKind>),
    /// The environment director's coupling (RENDER-03-18): `environment modern|original`.
    Environment(sf_render::orchestra::Coupling),
    /// The classic-look switches (RENDER-08): `classic water|sky|light|all|off` and
    /// `none|modern` - which parts draw the original's rules from here on. Presentation
    /// only; the sim never reads it.
    Classic(sf_render::classic::ClassicLook),
    GroundTone(sf_render::lighting::GroundTone),
    /// The screen-space ambient occlusion (lane visao31): `ao on|off` - the objects' small-radius
    /// contact darkening from the next frame on. Presentation only; the sim never reads it.
    Ao(bool),
    /// The cautious bloom (lane visao31): `bloom on|off` - the light above white added back from
    /// the next frame on. It needs the process to have started with the setting on (the window
    /// then draws the scene into its linear target); `bloom off` there is the identical picture
    /// without the glow, so a review can hold the pair in one run.
    Bloom(bool),
    /// The ground's detail-normal level from the next frame on (ours, `RENDER-01-83`):
    /// `normalmaps off|low|medium|high`. The ground's array carries the generated maps when the
    /// run boots with a level on; this step switches the ratio's strength and cap live, so one
    /// take can hold Off/Low/Medium/High on the same view. Presentation only; a material built
    /// with a level keeps its own strength.
    NormalMaps(sf_render::devtweak::NormalMaps),
    /// The cloth switch (RENDER-10): `cloth on|off` - capes and robe skirts swing from here on.
    /// Presentation only; the sim never reads it.
    Cloth(bool),
    /// The cut birds (BIRDS-01, restored content): `birds on|off` - the flocks fly over the map from
    /// the next tick on, as the Graphics page's `Birds` row switches them. Presentation only.
    Birds(bool),
    /// The ground traces (TRACES-01, ours): `traces on|off`, as the Graphics page's `GroundTraces`
    /// row switches them. Presentation only.
    Traces(bool),
    /// The Dynamic buildings row (DESTRUCT-01): `buildparts on|off` - buildings grow in parts and
    /// break into them, or rise and sink as in the original, from the next tick on. Presentation
    /// only.
    BuildParts(bool),
    /// `measure start` (`None`) begins a stretch, `measure NAME` ends it and prints its frames, the
    /// memory, the scene's size and the cloth (PERF-01-R27-measure208-1).
    Measure(Option<String>),
    /// `cloth full`: the cloth on, and every figure in view running it however small
    /// (PERF-01-106); `cloth on` gives the tuning key back.
    ClothFull,
    /// The wind's ambient particles (RENDER-04 V-07, ours): `ambient off|low|high` - the leaves,
    /// the dust and the embers ride the map's wind from here on. Presentation only.
    Ambient(sf_render::quality::Ambient),
    /// The cut-outs' smooth magnified outline (RENDER-05-4): `cutoutedge
    /// on|off|auto` (`auto`: the light decides), and `cutoutedge sheets` (on, the HD black sheets
    /// too). Presentation only.
    CutoutEdge(Option<bool>, bool),
    /// The dialog countershot switch (DIALOG-01-20): `dialogcam on|off`. Presentation only.
    DialogCam(bool),
    /// The post-process anti-aliasing (ours, V-10): `postaa off|fxaa`. Presentation only; the A/B
    /// of the review scenario, which holds each state for the owner to judge.
    PostAa(sf_render::post_aa::Preset),
    /// The contrast-adaptive sharpening after it: `sharpness off|low|high`. Presentation only.
    Sharpness(sf_render::post_aa::Sharpness),
    /// Lighting Extreme on or off mid-run: `xlight on|off` (presentation only; on top of
    /// `set lighting modern`).
    XLight(bool),
    /// A row of Lighting Extreme's tuning registry (`sf_render::xtune`): `xtune <name> <value>`,
    /// `xtune reset` (every row back to its default). Presentation only.
    XTune(Option<(String, f32)>),
    /// Pin the day hour mid-run (`hour H`, 0..24): the light, fog and sky jump to it and
    /// hold; `hour off` gives the boot pin's or the game clock's hour back.
    Hour(Option<f32>),
    /// `hour H run`: the sun starts at hour H and runs with the game (RENDER-01-71).
    HourRun(f32),
    /// A spell gush at a map cell (RENDER-04: `gush X,Y [radius] [strength]`); the renderer
    /// stamps the birth from its own clock, so the push runs from the next draw on.
    Gush(f32, f32, f32, f32),
    /// Pin the capture camera: eye x, y, z and target x, y, z in renderer space.
    View([f32; 6]),
    /// `view off`: release a pinned capture camera.
    ViewOff,
    /// `view follow ai_wave Y`: pin the capture camera on the campaign attack wave, over the
    /// ground height `Y` (renderer units), and keep it there as the wave walks.
    ViewFollow(f32),
    Tap(LiveKey),
    KeyDown(LiveKey),
    KeyUp(LiveKey),
    Hold(LiveKey, f32),
    Text(String),
    Capture(String),
    Expect(Cond),
    Setup(Setup),
    Note(String),
    /// Remember the figure a target means (`let m = nearest hostile`); `figure $m` and `$m` in
    /// paths use it afterwards.
    Let(String, Target),
    /// Write a snapshot value into the log (and stderr): for finding out what to aim at.
    Print(String),
    /// `keep NAME <path>`: remember what a path reads now; a later `expect <path> == %NAME`
    /// compares against it (portalfx20: the same map after a portal against its fresh load).
    Keep(String, String),
    /// `keep NAME <path> except PREFIX...`: the array the path reads with every string row that
    /// begins with one of the prefixes left out. The portal guard leaves out the player's razed
    /// buildings and freed monuments, which the removal pass takes off a map before its dump
    /// (CAMPAIGN-01-24), so the rest of the world's effect rows still compare exactly.
    KeepExcept(String, String, Vec<String>),
    /// `watch N <path>...`: write these values into the log every tick for `N` ticks, with the
    /// tick number, so a scenario shows a sequence (a wave spawning and dying) and not a
    /// snapshot.
    Watch {
        ticks: u64,
        paths: Vec<String>,
    },
    /// `set map PATH` mid-run: leave the game and start `PATH` as its own run (a review that
    /// walks a snow map and then a lava map in one take).
    SetMap(String),
    /// `quicksave`: write the quicksave slot now, through the shell's own save; a failed write
    /// fails the step (the F7 key only says so in a notice a scenario never reads).
    Quicksave,
    /// `load NAME`: the named save (`quick` = the quicksave slot, else a file of the save root or
    /// of the fixture's read-only folders) replaces the running game; a missing file fails the
    /// step, so a scenario can never pass on whatever an old save holds.
    Load(String),
}

#[derive(Clone, Debug)]
pub struct Step {
    pub line: usize,
    pub text: String,
    pub op: Op,
}

#[derive(Clone, Debug)]
pub struct Scenario {
    pub name: String,
    pub settings: Settings,
    pub steps: Vec<Step>,
}

/// The key named `name` (case-insensitive).
pub fn key_named(name: &str) -> Option<LiveKey> {
    Some(match name.to_ascii_lowercase().as_str() {
        "up" => LiveKey::Up,
        "down" => LiveKey::Down,
        "left" => LiveKey::Left,
        "right" => LiveKey::Right,
        "w" => LiveKey::W,
        "a" => LiveKey::A,
        "s" => LiveKey::S,
        "d" => LiveKey::D,
        "q" => LiveKey::Q,
        "e" => LiveKey::E,
        "i" => LiveKey::I,
        "b" => LiveKey::B,
        "c" => LiveKey::C,
        "f" => LiveKey::F,
        "g" => LiveKey::G,
        "h" => LiveKey::H,
        "j" => LiveKey::J,
        "k" => LiveKey::K,
        "l" => LiveKey::L,
        "m" => LiveKey::M,
        "n" => LiveKey::N,
        "o" => LiveKey::O,
        "p" => LiveKey::P,
        "r" => LiveKey::R,
        "t" => LiveKey::T,
        "u" => LiveKey::U,
        "v" => LiveKey::V,
        "x" => LiveKey::X,
        "y" => LiveKey::Y,
        "z" => LiveKey::Z,
        "tab" => LiveKey::Tab,
        "home" => LiveKey::Home,
        "end" => LiveKey::End,
        "delete" | "del" => LiveKey::Delete,
        "alt" => LiveKey::Alt,
        "pause" => LiveKey::Pause,
        "f1" => LiveKey::F1,
        "f2" => LiveKey::F2,
        "f3" => LiveKey::F3,
        "f4" => LiveKey::F4,
        "f6" => LiveKey::F6,
        "f7" => LiveKey::F7,
        "f8" => LiveKey::F8,
        "f11" => LiveKey::F11,
        "f12" => LiveKey::F12,
        "pageup" => LiveKey::PageUp,
        "pagedown" => LiveKey::PageDown,
        "escape" | "esc" => LiveKey::Escape,
        "space" => LiveKey::Space,
        "f5" => LiveKey::F5,
        "f9" => LiveKey::F9,
        "f10" => LiveKey::F10,
        "enter" | "return" => LiveKey::Enter,
        "backspace" => LiveKey::Backspace,
        "shift" => LiveKey::Shift,
        d if d.len() == 1 && d.chars().all(|c| c.is_ascii_digit()) => LiveKey::Digit(
            d.chars()
                .next()
                .and_then(|c| c.to_digit(10))
                .map_or(0, |n| n as u8),
        ),
        d if d.starts_with("numpad") && d[6..].chars().all(|c| c.is_ascii_digit()) => {
            LiveKey::Numpad(
                d[6..]
                    .chars()
                    .next()
                    .and_then(|c| c.to_digit(10))
                    .map_or(0, |n| n as u8),
            )
        }
        "ctrl" | "control" => LiveKey::Ctrl,
        "insert" => LiveKey::Insert,
        "numpadplus" => LiveKey::NumpadPlus,
        "numpadminus" => LiveKey::NumpadMinus,
        "numpadstar" => LiveKey::NumpadStar,
        _ => return None,
    })
}

fn flag(s: &str) -> Result<bool, String> {
    match s {
        "on" | "true" | "yes" | "1" => Ok(true),
        "off" | "false" | "no" | "0" => Ok(false),
        other => Err(format!("expected on/off, got '{other}'")),
    }
}

fn num<T: std::str::FromStr>(s: Option<&&str>, what: &str) -> Result<T, String> {
    let s = s.ok_or_else(|| format!("missing {what}"))?;
    s.parse()
        .map_err(|_| format!("'{s}' is not a valid {what}"))
}

fn secs(token: &str) -> Result<f32, String> {
    if let Some(ms) = token.strip_suffix("ms") {
        return ms
            .parse::<f32>()
            .map(|v| v / 1000.0)
            .map_err(|_| format!("'{token}' is not a time"));
    }
    token
        .trim_end_matches('s')
        .parse()
        .map_err(|_| format!("'{token}' is not a time in seconds"))
}

/// Parse a target from the front of `t`; returns it and the tokens it used.
fn target(t: &[&str]) -> Result<(Target, usize), String> {
    let (tg, used) = base(t)?;
    // `T at dx,dy`: the target shifted by window pixels (the grace-box proof clicks near, not
    // on, a figure).
    if t.get(used) == Some(&"at") {
        let dx = num(t.get(used + 1), "dx")?;
        let dy = num(t.get(used + 2), "dy")?;
        return Ok((Target::At(Box::new(tg), dx, dy), used + 3));
    }
    Ok((tg, used))
}

fn base(t: &[&str]) -> Result<(Target, usize), String> {
    let head = *t.first().ok_or("missing target")?;
    let two = |t: &[&str]| -> Result<(f32, f32), String> {
        Ok((num(t.get(1), "x")?, num(t.get(2), "y")?))
    };
    Ok(match head {
        "px" => {
            let (x, y) = two(t)?;
            (Target::Px(x, y), 3)
        }
        "canvas" => {
            let (x, y) = two(t)?;
            (Target::Canvas(x, y), 3)
        }
        "frac" => {
            let (x, y) = two(t)?;
            (Target::Frac(x, y), 3)
        }
        "figure" => match t.get(1).and_then(|s| s.strip_prefix('$')) {
            Some(name) => (Target::Var(name.to_string()), 2),
            None => (Target::Figure(num(t.get(1), "figure slot")?), 2),
        },
        "hero" => (Target::Hero, 1),
        "body" => {
            let (inner, used) = base(t.get(1..).unwrap_or(&[]))?;
            if !matches!(
                inner,
                Target::Figure(_)
                    | Target::Var(_)
                    | Target::Hero
                    | Target::Nearest(_)
                    | Target::Summon(_)
            ) {
                return Err("body T: T is a figure target (figure N, figure $v, hero...)".into());
            }
            (Target::Body(Box::new(inner)), used + 1)
        }
        "nearest" => {
            let who = match t.get(1).copied() {
                Some("npc") => {
                    let id: u32 = num(t.get(2), "npc id")?;
                    (Target::Nearest(Who::Npc(id)), 3)
                }
                Some("hostile" | "monster") => (Target::Nearest(Who::Hostile), 2),
                Some("lootable") => (Target::Nearest(Who::Lootable), 2),
                Some("corpse") => (Target::Nearest(Who::Corpse), 2),
                Some("ally") => (Target::Nearest(Who::Ally), 2),
                Some("neutral") => (Target::Nearest(Who::Neutral), 2),
                Some("worker") => (Target::Nearest(Who::Worker), 2),
                Some("free_worker") => (Target::Nearest(Who::FreeWorker), 2),
                Some("merchant") => (Target::Nearest(Who::Merchant), 2),
                Some("runehero") => (Target::Nearest(Who::RuneHero), 2),
                other => return Err(format!("nearest what? {other:?}")),
            };
            who
        }
        "summon" => (Target::Summon(num(t.get(1), "summon number")?), 2),
        "cell" => {
            let x: u16 = num(t.get(1), "cell x")?;
            let y: u16 = num(t.get(2), "cell y")?;
            (Target::Cell(x, y), 3)
        }
        "computer" => (Target::Computer(num(t.get(1), "computer seat")?), 2),
        "army" => (Target::Army, 1),
        "monument" => (Target::Monument, 1),
        // The open ground nearest the middle of the view (a right click in the world that needs
        // no building site, buildq20's queued-plan cancel).
        "ground" => (Target::Ground, 1),
        "lastbindstone" => (Target::LastBindstone, 1),
        "site" => (Target::Site(num(t.get(1), "building kind")?), 2),
        "resource" => (
            Target::Resource(t.get(1).ok_or("resource tree|stone")?.to_string()),
            2,
        ),
        "chest" => (Target::Chest, 1),
        "building" => match t.get(1).and_then(|s| s.parse::<u8>().ok()) {
            Some(k) => (Target::Building(Some(k)), 2),
            None => (Target::Building(None), 1),
        },
        "building_body" => match t.get(1).and_then(|s| s.parse::<u8>().ok()) {
            Some(k) => (Target::BuildingBody(Some(k)), 2),
            None => (Target::BuildingBody(None), 1),
        },
        "button" => (
            Target::Button(t.get(1).ok_or("button needs a name")?.to_string()),
            2,
        ),
        "hud" => (
            Target::Hud(t.get(1).ok_or("hud needs a name")?.to_string()),
            2,
        ),
        "group" => (Target::Group(num(t.get(1), "group number")?), 2),
        "heroslot" => (Target::HeroSlot(num(t.get(1), "slot number")?), 2),
        "rts" => (
            Target::Rts(t.get(1).ok_or("rts needs a button name")?.to_string()),
            2,
        ),
        "buildmenu" => (Target::BuildMenu(num(t.get(1), "building kind")?), 2),
        "buildrace" => (Target::BuildRace(num(t.get(1), "engine race")?), 2),
        "buildqueue" => (Target::BuildQueue(num(t.get(1), "queue place")?), 2),
        "charwin" => {
            let n = t.len().clamp(2, 4);
            (Target::Charwin(t.get(1..n).unwrap_or(&[]).join(" ")), n)
        }
        "options" => {
            let n = t.len().clamp(2, 4);
            (Target::Options(t.get(1..n).unwrap_or(&[]).join(" ")), n)
        }
        "saveload" => {
            let n = t.len().clamp(2, 4);
            (Target::Saveload(t.get(1..n).unwrap_or(&[]).join(" ")), n)
        }
        "loot" => {
            let part = t.get(1).ok_or("loot needs slot N, all or close")?;
            if *part == "slot" {
                let n: usize = num(t.get(2), "slot number")?;
                (Target::Loot(format!("slot {n}")), 3)
            } else {
                (Target::Loot((*part).to_string()), 2)
            }
        }
        "trade" => {
            let part = t
                .get(1)
                .ok_or("trade needs stack, tab, arrow, button or close")?;
            match *part {
                "stack" | "tab" => {
                    let side = t.get(2).ok_or("trade stack|tab buy|sell N")?;
                    // `stack sell item 2107` / `stack buy item 783`: a stack by its item id
                    // (micro, macro 5) - the tutorial's gem sale and worker-rune purchase.
                    if *part == "stack" && t.get(3) == Some(&"item") {
                        let item: u16 = num(t.get(4), "item id")?;
                        return Ok((Target::Trade(format!("stack {side} item {item}")), 5));
                    }
                    let n: usize = num(t.get(3), "number")?;
                    (Target::Trade(format!("{part} {side} {n}")), 4)
                }
                "arrow" => (
                    Target::Trade(format!("arrow {}", t.get(2).ok_or("arrow more|less")?)),
                    3,
                ),
                other => (Target::Trade(other.to_string()), 2),
            }
        }
        other => return Err(format!("unknown target '{other}'")),
    })
}

fn only_target(t: &[&str]) -> Result<Target, String> {
    let (tg, used) = target(t)?;
    if t.len() > used {
        return Err(format!(
            "unexpected '{}' after the target",
            t.get(used).copied().unwrap_or("")
        ));
    }
    Ok(tg)
}

fn cond(t: &[&str]) -> Result<Cond, String> {
    let path = t.first().ok_or("missing path")?;
    let cmp_s = t.get(1).ok_or("missing comparison")?;
    let cmp = Cmp::parse(cmp_s).ok_or_else(|| format!("'{cmp_s}' is not a comparison"))?;
    let raw = t.get(2..).unwrap_or(&[]).join(" ");
    if raw.is_empty() {
        return Err("missing value".into());
    }
    let value = serde_json::from_str(&raw).unwrap_or(serde_json::Value::String(raw));
    Ok(Cond {
        path: (*path).to_string(),
        cmp,
        value,
    })
}

fn btn(s: &str) -> Result<Btn, String> {
    match s {
        "left" => Ok(Btn::Left),
        "middle" => Ok(Btn::Middle),
        "right" => Ok(Btn::Right),
        other => Err(format!("'{other}' is not a mouse button")),
    }
}

fn key(s: Option<&&str>) -> Result<LiveKey, String> {
    let s = s.ok_or("missing key name")?;
    key_named(s).ok_or_else(|| format!("'{s}' is not a key the game reads"))
}

fn setting(settings: &mut Settings, t: &[&str]) -> Result<(), String> {
    let name = t.first().copied().ok_or("set what?")?;
    let value = t.get(1).copied();
    let need = || value.ok_or_else(|| format!("set {name} needs a value"));
    match name {
        "window" => settings.window = (num(t.get(1), "width")?, num(t.get(2), "height")?),
        "fullscreen" => settings.fullscreen = flag(need()?)?,
        "windowmode" => {
            settings.fullscreen = match need()? {
                "borderless" | "fullscreen" => true,
                "windowed" => false,
                other => {
                    return Err(format!(
                        "'{other}' is not a window mode (borderless|windowed)"
                    ))
                }
            }
        }
        "intro" => settings.intro = flag(need()?)?,
        "autostart" => settings.autostart = flag(need()?)?,
        "mp_host" => settings.mp.host = flag(need()?)?,
        "mp_join" => settings.mp.join = Some(need()?.to_string()),
        "mp_joiner" => settings.mp.joiner = flag(need()?)?,
        "mp_joiner_scenario" => settings.mp.joiner_scenario = Some(need()?.to_string()),
        "mp_rejoiner_scenario" => settings.mp.rejoiner_scenario = Some(need()?.to_string()),
        "mp_rejoiner_delay" => settings.mp.rejoiner_delay_s = num::<u64>(t.get(1), "seconds")?,
        "mp_joiner_visible" => {
            settings.mp.joiner_visible_at = Some(num::<i32>(t.get(1), "pixels")?)
        }
        "mp_controls" => settings.mp.controls = flag(need()?)?,
        "mp_port" => settings.mp.port = num::<u16>(t.get(1), "port")?,
        "mp_workers" => settings.mp.workers = num::<u8>(t.get(1), "workers per seat")?,
        "mp_stock" => settings.mp.stock = num::<u32>(t.get(1), "goods per seat")?,
        "mp_map" => settings.mp.map = Some(need()?.to_string()),
        "mp_seats" => settings.mp.seats = Some(need()?.to_string()),
        "mp_teams" => {
            settings.mp.teams = need()?
                .split(',')
                .map(|v| v.trim().parse::<u8>().map_err(|e| format!("mp_teams: {e}")))
                .collect::<Result<Vec<_>, _>>()?
        }
        "mp_team" => settings.mp.team = num::<u8>(t.get(1), "team")?,
        "mp_password" => settings.mp.password = need()?.to_string(),
        "mp_name" => settings.mp.name = Some(need()?.to_string()),
        // `set mp_alter exe|gamedata|jobdata`: report a different install's file in the join
        // handshake (NET-01-01; the second install this machine does not have).
        "mp_alter" => settings.mp.alter = Some(need()?.to_string()),
        // `set mp_router_refuses 403|606`: the internet step takes a recorded router refusal and
        // a recorded symmetric NAT instead of asking the router and the STUN servers.
        "mp_router_refuses" => {
            let code = num::<u16>(t.get(1), "UPnP error code")?;
            if !matches!(code, 403 | 606) {
                return Err(format!("mp_router_refuses 403|606, not {code}"));
            }
            settings.mp.router_refuses = Some(code);
        }
        // `set freegame_saves sources|own`: where the free game's newest character is looked for.
        "freegame_saves" => {
            settings.mp.character_sources = match need()? {
                "sources" => true,
                "own" => false,
                other => return Err(format!("freegame_saves sources|own, not '{other}'")),
            }
        }
        "mp_chat" => settings.mp.chat = Some(t.get(1..).map(|w| w.join(" ")).unwrap_or_default()),
        "tutorial" => settings.tutorial = flag(need()?)?,
        "scripts" => settings.scripts = flag(need()?)?,
        "art" => settings.art = flag(need()?)?,
        "border_scroll" => settings.border_scroll = flag(need()?)?,
        "cloak" => settings.cloak = flag(need()?)?,
        // `set avatar_head female|male <n>`: the head (chunk 2049 id, from 1) the created hero
        // takes, so a scenario can look at any avatar head (FACE-02-43).
        "avatar_head" => {
            let female = match need()? {
                "female" => true,
                "male" => false,
                other => return Err(format!("avatar_head female|male <n>, not '{other}'")),
            };
            settings.avatar_head = Some((female, num::<u16>(t.get(2), "head")?));
        }
        "hdtextures" => settings.hd_textures = Some(flag(need()?)?),
        "hdmodels" => settings.hd_models = Some(flag(need()?)?),
        // The generated normal-map look (ours, RENDER-01-90; owner 2026-12-06):
        // off (the SF1 look), low (0.6), medium (1.0, what "on" picks) or high (1.5).
        "normalmaps" => {
            let word = need()?;
            settings.normal_maps = Some(
                sf_render::devtweak::NormalMaps::from_name(word)
                    .ok_or_else(|| format!("normalmaps off|low|medium|high, not '{word}'"))?,
            );
        }
        "figuresegments" => {
            settings.figure_segments = Some(num::<u32>(t.get(1), "figuresegments")?)
        }
        "daylight" => settings.daylight = flag(need()?)?,
        "devtweak" => settings.devtweak = flag(need()?)?,
        "bloom" => settings.bloom = flag(need()?)?,
        "hud_verify" => settings.hud_verify = flag(need()?)?,
        // `set lighting modern`: this run draws the Modern light (the player's Moderate level)
        // although the harness pins the calibrated one for every other scenario.
        "lighting" => {
            (settings.modern_light, settings.extreme_light) = match need()? {
                "modern" => (true, false),
                "extreme" => (true, true),
                other => return Err(format!("lighting modern|extreme, not '{other}'")),
            }
        }
        "hour" => {
            let h = num::<f32>(t.get(1), "hour")?;
            settings.hour = Some((h.rem_euclid(24.0)).round() as u8 % 24);
        }
        "wallclock" => settings.wallclock = flag(need()?)?,
        // A folder of custom campaigns to list (MOD-02-19); relative to the working directory.
        "campaigns" => settings.campaigns = Some(std::path::PathBuf::from(need()?)),
        // The run's mods root (SFSF's `sfsf/screens.json` and any other mod file live under it):
        // set as `OPENFORCE_MODS_ROOT` before the boot; relative to the working directory.
        "mods" => settings.mods = Some(std::path::PathBuf::from(need()?)),
        // `set join_lan ADDR`: boot straight into the LAN join against that address
        // (MODREPO-01-149), the same as `--join-lan`.
        "join_lan" => settings.join_lan = Some(need()?.to_string()),
        "hero" => {
            let (x, y) = need()?.split_once(',').ok_or("hero is X,Y")?;
            settings.hero = Some((
                x.trim().parse().map_err(|_| "bad hero x")?,
                y.trim().parse().map_err(|_| "bad hero y")?,
            ));
        }
        "hero_spells" => {
            settings.hero_spells = Some(
                need()?
                    .split(',')
                    .map(|p| {
                        p.trim()
                            .parse()
                            .map_err(|_| "hero_spells is ID,ID,..".to_string())
                    })
                    .collect::<Result<_, _>>()?,
            );
        }
        "map" => settings.map = Some(PathBuf::from(need()?)),
        // The full game on this map at once, as `--start-map` starts it from the command line
        // (the editor's Play).
        "start_map" => settings.start_map = Some(PathBuf::from(need()?)),
        "frame_dir" => settings.frame_dir = Some(PathBuf::from(need()?)),
        // A save fixture folder (kb-r63c item 1): its `own/` part replaces the run's save root
        // before the game reads anything, and its `readonly/` part is what the lists read besides
        // the root - no folder of the machine's own. `cargo xtask scenarios` builds it under
        // `target/` from the local retail saves when it is missing. Relative paths resolve against
        // the Rust root, not the working directory.
        "save_fixture" => settings.save_fixture = Some(PathBuf::from(need()?)),
        // A settings file the run starts from (`set config PATH`): copied into the run's own file
        // before the boot (settingsload20), so the file the game writes is never a player's.
        "config" => settings.config = Some(PathBuf::from(need()?)),
        "speed" => settings.speed = num::<f32>(t.get(1), "speed")?.clamp(0.1, 50.0),
        "timeout" => settings.timeout_s = secs(need()?)?,
        "known_failure" => settings.known_failure = Some(t.get(1..).unwrap_or(&[]).join(" ")),
        // Read by `cargo xtask scenarios` (the suite's listing), not by the run: `retired <why>`
        // keeps a superseded scenario out of the suite (it still runs by name), and
        // `covers <area,area>` names the areas `gate --changed` plays it for.
        "retired" | "covers" => {}
        // Read by `cargo xtask scenarios`: the scenario needs the converted game folder
        // although none of its `set` lines says so (faces, converted videos).
        "gamedata" => match need()? {
            "needed" => {}
            other => return Err(format!("gamedata needed, not '{other}'")),
        },
        other => return Err(format!("unknown setting '{other}'")),
    }
    Ok(())
}

/// One line: the steps it stands for (`repeat N <step>` is N of them, a `set` is none).
fn parse_line(settings: &mut Settings, text: &str) -> Result<Vec<Op>, String> {
    // `set map map PATH` (a review's mid-run map change) is a step, not a run setting.
    if let Some(rest) = text.strip_prefix("set map map ") {
        return Ok(vec![Op::SetMap(rest.trim().to_string())]);
    }
    if text.trim() == "handover" {
        return Ok(vec![Op::HandOver]);
    }
    if text.trim() == "quicksave" {
        return Ok(vec![Op::Quicksave]);
    }
    if let Some(rest) = text.strip_prefix("load ") {
        let name = rest.trim();
        if name.is_empty() || name.contains(char::is_whitespace) {
            return Err("load NAME (one save name, or `quick`)".into());
        }
        return Ok(vec![Op::Load(name.to_string())]);
    }
    if let Some(rest) = text.strip_prefix("repeat ") {
        let (n, inner) = rest.trim().split_once(' ').ok_or("repeat N <step>")?;
        let n: usize = n.parse().map_err(|_| "repeat needs a count")?;
        let ops = parse_line(settings, inner.trim())?;
        let mut out = Vec::new();
        for _ in 0..n.min(1000) {
            out.extend(ops.iter().cloned());
        }
        return Ok(out);
    }
    Ok(parse_one(settings, text)?.into_iter().collect())
}

fn parse_one(settings: &mut Settings, text: &str) -> Result<Option<Op>, String> {
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let Some((&verb, rest)) = tokens.split_first() else {
        return Ok(None);
    };
    let op = match verb {
        "set" => {
            setting(settings, rest)?;
            return Ok(None);
        }
        "wait" => {
            let arg = rest.first().ok_or("wait how long?")?;
            Op::Wait(if let Some(n) = arg.strip_suffix('f') {
                Wait::Frames(n.parse().map_err(|_| "bad frame count")?)
            } else if let Some(n) = arg.strip_suffix('w') {
                Wait::Wall(secs(n)?)
            } else if let Some(n) = arg.strip_suffix('t') {
                Wait::Ticks(n.parse().map_err(|_| "bad tick count")?)
            } else {
                Wait::Seconds(secs(arg)?)
            })
        }
        "wait_until" => {
            // `wait_until <path> <cmp> <value...> [within <seconds>] [unless <path> <cmp> <value...>]`
            let unless = rest.iter().position(|t| *t == "unless");
            let abort = match unless {
                Some(i) => Some(cond(rest.get(i + 1..).unwrap_or(&[]))?),
                None => None,
            };
            let head = rest.get(..unless.unwrap_or(rest.len())).unwrap_or(&[]);
            let (body, limit) = match head.iter().position(|t| *t == "within") {
                Some(i) => (
                    head.get(..i).unwrap_or(&[]),
                    secs(head.get(i + 1).ok_or("within how long?")?)?,
                ),
                None => (head, 30.0),
            };
            match abort {
                Some(abort) => Op::WaitUntilUnless(cond(body)?, limit, abort),
                None => Op::WaitUntil(cond(body)?, limit),
            }
        }
        "move" => Op::Move(only_target(rest)?),
        "click" | "rclick" | "mclick" => {
            let (button, args) = match (verb, rest.first().copied()) {
                ("rclick", _) => (Btn::Right, rest),
                ("mclick", _) => (Btn::Middle, rest),
                (_, Some(b @ ("left" | "right" | "middle"))) => {
                    (btn(b)?, rest.get(1..).unwrap_or(&[]))
                }
                _ => (Btn::Left, rest),
            };
            Op::Click(button, only_target(args)?)
        }
        "double" => Op::Double(only_target(rest)?),
        "down" => Op::Down(btn(rest.first().copied().unwrap_or("left"))?),
        "up" => Op::Up(btn(rest.first().copied().unwrap_or("left"))?),
        "drag" => {
            // `drag [button] <target> to <target>`
            let (button, args) = match rest.first().copied() {
                Some(b @ ("left" | "right" | "middle")) => (btn(b)?, rest.get(1..).unwrap_or(&[])),
                _ => (Btn::Left, rest),
            };
            let at = args.iter().position(|t| *t == "to").ok_or("drag A to B")?;
            Op::Drag(
                button,
                only_target(args.get(..at).unwrap_or(&[]))?,
                only_target(args.get(at + 1..).unwrap_or(&[]))?,
            )
        }
        "pan_to" => Op::PanTo(only_target(rest)?),
        "devmenu" => {
            // `devmenu row TEXT` (round 26): drive the panel's selection to a row by its label.
            match rest.first() {
                Some(&"row") => {
                    let want = rest.get(1..).unwrap_or(&[]).join(" ");
                    if want.is_empty() {
                        return Err("devmenu row WHAT (part of the row's label)".into());
                    }
                    Op::DevMenuRow(want)
                }
                _ => return Err("devmenu row WHAT (part of the row's label)".into()),
            }
        }
        "speed" => Op::Speed(num::<f32>(rest.first(), "speed")?.clamp(0.1, 50.0)),
        "window" => {
            let (w, h) = (num(rest.first(), "width")?, num(rest.get(1), "height")?);
            if !(320..=7680).contains(&w) || !(240..=4320).contains(&h) {
                return Err(format!("window {w} {h}: outside 320x240 to 7680x4320"));
            }
            Op::Window(w, h)
        }
        "clock" => Op::Clock(num::<f32>(rest.first(), "clock")?.max(0.0)),
        "sea" => {
            let look = SeaLook::from_name(
                rest.first()
                    .copied()
                    .ok_or("sea is calm|swell|magic|flash")?,
            )
            .ok_or_else(|| {
                format!(
                    "sea is calm|swell|magic|flash, got '{}'",
                    rest.first().unwrap_or(&"")
                )
            })?;
            let flash = rest
                .get(1)
                .map(|v| v.parse::<f32>().map_err(|_| "sea flash is 0..1"))
                .transpose()?
                .unwrap_or(if look == SeaLook::Flash { 0.85 } else { 0.0 })
                .clamp(0.0, 1.0);
            Op::Sea(look, flash)
        }
        "weather" if rest.first() == Some(&"sim") => Op::WeatherSim,
        "weather" => {
            let name = rest
                .first()
                .copied()
                .ok_or("weather is clear|overcast|rain|storm|snow|fog")?;
            let kind = sf_render::weather::WeatherKind::from_name(name).ok_or_else(|| {
                format!("weather is clear|overcast|rain|storm|snow|fog, got '{name}'")
            })?;
            let hold = rest
                .get(1)
                .map(|token| secs(token).map_err(|_| "the weather hold is a time in seconds"))
                .transpose()?
                .filter(|hold| *hold > 0.0);
            // The third number is the transition (0x00879330's third argument): below 1 snaps.
            let transition = rest
                .get(2)
                .map(|token| secs(token).map_err(|_| "the weather transition is a time in seconds"))
                .transpose()?;
            Op::Weather(kind, hold, transition)
        }
        "wind" if rest.first() == Some(&"off") => Op::WindOff,
        "wind_schedule" if rest.first() == Some(&"off") => Op::WindScheduleOff,
        "wind_schedule" => {
            // `wind_schedule DRIFT GUST` (RENDER-04 §12): the review's pin of the map's own
            // schedule - the drift's share of the kind's wind and the gust's share, 0..1.
            Op::WindSchedule(
                num::<f32>(rest.first(), "drift")?.clamp(0.0, 3.0),
                num::<f32>(rest.get(1), "gust")?.clamp(0.0, 1.0),
            )
        }
        "devweather" => {
            let name = rest
                .first()
                .copied()
                .ok_or("devweather is clear|overcast|rain|storm|snow|fog|off")?;
            if name == "off" {
                Op::DevWeather(None)
            } else {
                Op::DevWeather(Some(
                    sf_render::weather::WeatherKind::from_name(name).ok_or_else(|| {
                        format!(
                            "devweather is clear|overcast|rain|storm|snow|fog|off, got '{name}'"
                        )
                    })?,
                ))
            }
        }
        "environment" => match rest.first().copied() {
            Some("modern") => Op::Environment(sf_render::orchestra::Coupling::Modern),
            Some("original") => Op::Environment(sf_render::orchestra::Coupling::Original),
            _ => return Err("environment is modern|original".into()),
        },
        "classic" => {
            // `classic water|sky|light|all|off|modern` (RENDER-08): the parts that draw the
            // original's rules. `off` (= `modern`) clears every part; a list like
            // `classic water,light` (or `classic "water, light"`) sets exactly those.
            let word = rest
                .first()
                .copied()
                .ok_or("classic is water|sky|light|all|off|modern")?;
            Op::Classic(sf_render::classic::ClassicLook::parse(word))
        }
        "groundtone" => Op::GroundTone(
            // `groundtone off|rolloff|match` (RENDER-01-76): the correction
            // of the Modern ground, over the tuning key.
            rest.first()
                .and_then(|w| sf_render::lighting::GroundTone::from_name(w))
                .ok_or("groundtone is off|rolloff|match")?,
        ),
        // The post chain (lane visao31): `ao on|off` and `bloom on|off`, from the next frame on.
        "ao" => match rest.first().copied() {
            Some("on") => Op::Ao(true),
            Some("off") => Op::Ao(false),
            _ => return Err("ao is on|off".into()),
        },
        "bloom" => match rest.first().copied() {
            Some("on") => Op::Bloom(true),
            Some("off") => Op::Bloom(false),
            _ => return Err("bloom is on|off".into()),
        },
        // The ground's detail normal live (ours, RENDER-01-83): the level's strength and cap
        // from the next frame on (the setting's own words, without `set`).
        "normalmaps" => {
            let word = rest
                .first()
                .copied()
                .ok_or("normalmaps off|low|medium|high")?;
            Op::NormalMaps(
                sf_render::devtweak::NormalMaps::from_name(word)
                    .ok_or_else(|| format!("normalmaps off|low|medium|high, not '{word}'"))?,
            )
        }
        "cloth" => match rest.first().copied() {
            Some("on") => Op::Cloth(true),
            Some("off") => Op::Cloth(false),
            Some("full") => Op::ClothFull,
            _ => return Err("cloth is on|off|full".into()),
        },
        "measure" => match rest {
            ["start"] => Op::Measure(None),
            [name] => Op::Measure(Some((*name).to_string())),
            _ => return Err("measure start | measure NAME (one word)".into()),
        },
        "buildparts" => match rest.first().copied() {
            Some("on") => Op::BuildParts(true),
            Some("off") => Op::BuildParts(false),
            _ => return Err("buildparts is on|off".into()),
        },
        "birds" => match rest.first().copied() {
            Some("on") => Op::Birds(true),
            Some("off") => Op::Birds(false),
            _ => return Err("birds is on|off".into()),
        },
        "traces" => match rest.first().copied() {
            Some("on") => Op::Traces(true),
            Some("off") => Op::Traces(false),
            _ => return Err("traces is on|off".into()),
        },
        "ambient" => match rest.first().copied() {
            Some("off") => Op::Ambient(sf_render::quality::Ambient::Off),
            Some("low") => Op::Ambient(sf_render::quality::Ambient::Low),
            Some("high") => Op::Ambient(sf_render::quality::Ambient::High),
            _ => return Err("ambient is off|low|high".into()),
        },
        "cutoutedge" => match rest.first().copied() {
            Some("on") => Op::CutoutEdge(Some(true), false),
            Some("off") => Op::CutoutEdge(Some(false), false),
            Some("auto") => Op::CutoutEdge(None, true),
            Some("sheets") => Op::CutoutEdge(Some(true), true),
            _ => return Err("cutoutedge is on|off|auto|sheets".into()),
        },
        "dialogcam" => match rest.first().copied() {
            Some("on") => Op::DialogCam(true),
            Some("off") => Op::DialogCam(false),
            _ => return Err("dialogcam is on|off".into()),
        },
        // The post-process chain (ours, V-10): `postaa off|fxaa` and `sharpness off|low|high`.
        // Presentation only, for the review's A/B: the same view holds each state for 20 s.
        "postaa" => {
            let word = rest.first().copied().ok_or("postaa is off|fxaa")?;
            let preset = match word {
                "on" => sf_render::post_aa::Preset::Fxaa,
                _ => sf_render::post_aa::Preset::parse(word).ok_or("postaa is off|fxaa")?,
            };
            Op::PostAa(preset)
        }
        "xlight" => match rest.first().copied() {
            Some("on") => Op::XLight(true),
            Some("off") => Op::XLight(false),
            _ => return Err("xlight is on|off".into()),
        },
        "xtune" => match rest {
            ["reset"] => Op::XTune(None),
            [name, value] => {
                let Some(knob) = sf_render::xtune::find(name) else {
                    return Err(format!("xtune: no row {name}"));
                };
                let value = match *value {
                    "on" => 1.0,
                    "off" => 0.0,
                    v => v
                        .parse::<f32>()
                        .map_err(|_| format!("xtune {name}: not a number: {v}"))?,
                };
                Op::XTune(Some((knob.name.to_string(), value)))
            }
            _ => return Err("xtune is <name> <value> | reset".into()),
        },
        "sharpness" => {
            let word = rest.first().copied().ok_or("sharpness is off|low|high")?;
            Op::Sharpness(
                sf_render::post_aa::Sharpness::parse(word).ok_or("sharpness is off|low|high")?,
            )
        }
        "hour" if rest.first() == Some(&"off") => Op::Hour(None),
        "hour" => {
            // `hour H` (0..24): pin the day hour from here on (the boot `set hour` stays the
            // start's value; this step re-pins it mid-run, RENDER-08's review lane).
            let h = num::<f32>(rest.first(), "hour")?;
            if !(-0.5..24.5).contains(&h) {
                return Err("hour is 0..24 (or `hour off`)".into());
            }
            match rest.get(1).copied() {
                None => Op::Hour(Some(h)),
                Some("run") => Op::HourRun(h),
                Some(_) => return Err("hour is `hour H [run]` or `hour off`".into()),
            }
        }
        "wind" => {
            // `wind DEGREES SPEED [GUSTINESS]` (RENDER-04): the map's own wind, degrees from
            // renderer +x rising towards +z, over the weather machine's until the run ends.
            Op::Wind(
                num::<f32>(rest.first(), "direction degrees")?,
                num::<f32>(rest.get(1), "strength")?,
                rest.get(2)
                    .map(|g| num::<f32>(Some(g), "gustiness"))
                    .transpose()?
                    .unwrap_or(0.35),
            )
        }
        "gush" => {
            // `gush X,Y [radius] [strength]` (RENDER-04): a blast at the cell, pushing the
            // plants in the reach outward.
            let (x, y) = rest
                .first()
                .ok_or("gush is X,Y [radius] [strength]")?
                .split_once(',')
                .ok_or("gush is X,Y [radius] [strength]")?;
            Op::Gush(
                x.trim().parse().map_err(|_| "bad gush x")?,
                y.trim().parse().map_err(|_| "bad gush y")?,
                rest.get(1)
                    .map(|r| r.parse::<f32>().map_err(|_| "bad gush radius"))
                    .transpose()?
                    .unwrap_or(6.0),
                rest.get(2)
                    .map(|s| s.parse::<f32>().map_err(|_| "bad gush strength"))
                    .transpose()?
                    .unwrap_or(1.6),
            )
        }
        // `view off`: the game's own camera again (portalfx20: a run that captures from pinned
        // cameras and then walks and clicks through the standard view).
        "view" if rest.first() == Some(&"off") => Op::ViewOff,
        "view" if rest.first() == Some(&"follow") => {
            if rest.get(1) != Some(&"ai_wave") {
                return Err("view follow ai_wave <target height>".into());
            }
            Op::ViewFollow(
                rest.get(2)
                    .and_then(|s| s.parse::<f32>().ok())
                    .ok_or("view follow ai_wave <target height>")?,
            )
        }
        "view" => {
            let text = rest.first().ok_or("view is ex,ey,ez,tx,ty,tz")?;
            let parts: Vec<&str> = text.split(',').map(str::trim).collect();
            if parts.len() != 6 {
                return Err("view is ex,ey,ez,tx,ty,tz".into());
            }
            let mut v = [0.0f32; 6];
            for (slot, part) in v.iter_mut().zip(parts) {
                *slot = part.parse().map_err(|_| "view is ex,ey,ez,tx,ty,tz")?;
            }
            Op::View(v)
        }
        "wheel" => Op::Wheel(num(rest.first(), "notches")?),
        "key" => Op::Tap(key(rest.first())?),
        "keydown" => Op::KeyDown(key(rest.first())?),
        "keyup" => Op::KeyUp(key(rest.first())?),
        "hold" => Op::Hold(
            key(rest.first())?,
            secs(rest.get(1).ok_or("hold how long?")?)?,
        ),
        "text" => Op::Text(rest.join(" ")),
        "capture" => Op::Capture(
            rest.first()
                .ok_or("capture needs a name")?
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
                .collect(),
        ),
        "expect" => Op::Expect(cond(rest)?),
        "setup" => {
            let what = rest.first().copied().ok_or("setup what?")?;
            let args = rest.get(1..).unwrap_or(&[]);
            Op::Setup(match what {
                "hero_at" => Setup::HeroAt(num(args.first(), "x")?, num(args.get(1), "y")?),
                "teleport" => Setup::Teleport(num(args.first(), "x")?, num(args.get(1), "y")?),
                "hero_beside" => match args.iter().position(|t| *t == "at") {
                    Some(i) => Setup::HeroBeside(
                        only_target(args.get(..i).unwrap_or(&[]))?,
                        num(args.get(i + 1), "distance")?,
                    ),
                    None => Setup::HeroBeside(only_target(args)?, 3),
                },
                "one_hit" => Setup::OneHit(only_target(args)?),
                "slay" => Setup::Slay(num(args.first(), "unit id")?),
                "spar" => Setup::Spar(
                    num(args.first(), "unit id")?,
                    num(args.get(1), "opponent's unit id")?,
                ),
                "act" => Setup::Act(
                    num(args.first(), "unit id")?,
                    num(args.get(1), "job")?,
                    num(args.get(2), "ticks")?,
                    args.get(3).map_or(Ok(0), |n| num(Some(n), "good"))?,
                ),
                "vanish" => Setup::Vanish(num(args.first(), "unit id")?),
                "talking" => Setup::Talking(
                    num(args.first(), "unit id")?,
                    match args.get(1).copied() {
                        Some("on") => true,
                        Some("off") => false,
                        _ => return Err("talking is UNIT on|off".into()),
                    },
                ),
                "variety" => Setup::Variety(match args.first().copied() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err("variety is on|off".into()),
                }),
                "ragdolls" => Setup::Ragdolls(match args.first().copied() {
                    Some("on") => true,
                    Some("off") => false,
                    _ => return Err("ragdolls is on|off".into()),
                }),
                "corpse_loot" => {
                    let (tg, used) = target(args)?;
                    let items = args
                        .get(used..)
                        .unwrap_or(&[])
                        .iter()
                        .map(|t| t.parse::<u16>().map_err(|_| format!("bad item '{t}'")))
                        .collect::<Result<Vec<_>, _>>()?;
                    Setup::CorpseLoot(tg, items)
                }
                "race" => {
                    let (tg, used) = target(args)?;
                    Setup::Race(tg, num(args.get(used), "race")?)
                }
                "hero_side" => {
                    let (tg, used) = target(args)?;
                    Setup::HeroSide(tg, num(args.get(used), "direction")?)
                }
                "damage" => {
                    let (tg, used) = target(args)?;
                    Setup::Damage(tg, num(args.get(used), "damage")?)
                }
                // `provoke ATTACKER TARGET`: the target takes a blow from the attacker that does
                // no harm, so it hates and fights it (COMBAT-01-03).
                "provoke" => {
                    let (from, used) = target(args)?;
                    let (to, _) = target(args.get(used..).unwrap_or(&[]))?;
                    Setup::Provoke(from, to)
                }
                "retreat_counter" => {
                    let (tg, used) = target(args)?;
                    Setup::RetreatCounter(tg, num(args.get(used), "retreat counter")?)
                }
                "rng" => Setup::Rng(
                    num(args.first(), "a")?,
                    num(args.get(1), "b")?,
                    num(args.get(2), "c")?,
                ),
                "mana" => Setup::Mana(num(args.first(), "mana")?),
                "mana_for" => {
                    let (tg, used) = target(args)?;
                    Setup::ManaFor(tg, num(args.get(used), "mana")?)
                }
                "select_nearby" => Setup::SelectNearby(num(args.first(), "count")?),
                // `setup vip [on|off]`: the harness's VIP switch on the avatar (the engine's
                // SetNoFightFlagTrue/False, SCRIPT-02-10). Without a word it is on, as before;
                // `off` clears flag 0x10000000 again (a long scenario that wants its fights).
                "vip" => {
                    if let Some(extra) = args.get(1) {
                        return Err(format!("vip takes on|off, got '{extra}'"));
                    }
                    Setup::Vip(match args.first() {
                        Some(word) => flag(word)?,
                        None => true,
                    })
                }
                "peace" => Setup::Peace,
                "team" => Setup::Team(num(args.first(), "owner")?, num(args.get(1), "team")?),
                "worker" => Setup::Worker(
                    num(args.first(), "owner")?,
                    num(args.get(1), "race")?,
                    num(args.get(2), "x")?,
                    num(args.get(3), "y")?,
                ),
                "stop" => Setup::Stop,
                "clear" => Setup::Clear(only_target(args)?),
                "clear_workers" => Setup::ClearWorkers,
                "alone" => Setup::Alone,
                "building" => {
                    // `setup building KIND X Y [complete] [for OWNER]`: the hero's player
                    // without `for` (the RTS scenarios); `for 0` stands in for another side's
                    // building (the assault scenario).
                    let complete = args.get(3) == Some(&"complete");
                    let owner = match args.get(3 + usize::from(complete)) {
                        Some(&"for") => {
                            let n: u16 = num(args.get(4 + usize::from(complete)), "owner")?;
                            Some(n)
                        }
                        _ => None,
                    };
                    Setup::Building(
                        num(args.first(), "kind")?,
                        num(args.get(1), "x")?,
                        num(args.get(2), "y")?,
                        complete,
                        owner,
                    )
                }
                "work" => Setup::Work(num(args.first(), "kind")?),
                "fell" => Setup::Fell(num(args.first(), "kind")?),
                "building_damage" => {
                    Setup::BuildingDamage(num(args.first(), "kind")?, num(args.get(1), "percent")?)
                }
                "cross" => Setup::Cross,
                "bow" => Setup::Bow(num(args.first(), "item")?),
                "equip" => Setup::Equip(num(args.first(), "slot")?, num(args.get(1), "item")?),
                "select_own" => Setup::SelectOwn,
                "select_army" => Setup::SelectArmy,
                "select_unit" => Setup::SelectUnit(num(args.first(), "unit id")?),
                "select_units" => Setup::SelectUnits(num(args.first(), "unit id")?),
                "select_hero" => Setup::SelectHero,
                "centre_camera" => Setup::CentreCamera,
                "memorise" => Setup::Memorise(
                    args.iter()
                        .map(|a| num(Some(a), "spell"))
                        .collect::<Result<_, _>>()?,
                ),
                "party" => {
                    let rest = args.get(1..).unwrap_or(&[]);
                    let (figure, used) = target(rest)?;
                    Setup::Party {
                        place: u8::try_from(num::<u16>(args.first(), "place")?)
                            .map_err(|_| "party place 0..4".to_string())?,
                        figure,
                        spells: rest
                            .iter()
                            .skip(used)
                            .map(|a| num(Some(a), "spell"))
                            .collect::<Result<_, _>>()?,
                    }
                }
                "reload_settings" => Setup::ReloadSettings,
                "mods_hotadd" => Setup::ModsHotAdd(PathBuf::from(
                    args.first().ok_or("mods_hotadd <fixture dir>")?,
                )),
                "mods_hotadd_cleanup" => Setup::ModsHotAddCleanup(PathBuf::from(
                    args.first().ok_or("mods_hotadd_cleanup <fixture dir>")?,
                )),
                "lan_mismatch" => Setup::LanMismatch(PathBuf::from(
                    args.first().ok_or("lan_mismatch <fixture ModList>")?,
                )),
                "lan_fake_host" => Setup::LanFakeHost(num(args.first(), "port")?),
                "lan_games" => Setup::LanGames(num(args.first(), "count")?),
                "pending_update" => Setup::PendingUpdate(
                    args.first()
                        .ok_or("pending_update <tag> (e.g. v0.2.0)")?
                        .to_string(),
                ),
                "pending_automatic" => match args.first().copied() {
                    Some("on") => Setup::PendingAutomatic(true),
                    Some("off") => Setup::PendingAutomatic(false),
                    _ => return Err("pending_automatic on|off".to_string()),
                },
                "facial" => Setup::Facial(match args.first().copied() {
                    Some("off") => 0,
                    Some("on" | "basic") => 1,
                    Some("full") => 2,
                    _ => return Err("facial off|basic|full".into()),
                }),
                "face_view" if args.first() == Some(&"off") => Setup::FaceView(None),
                "face_view" if args.first() == Some(&"unit") => Setup::FaceView(Some((
                    FaceTarget::Unit(num(args.get(1), "unit id")?),
                    num(args.get(2), "distance")?,
                    0.0,
                    // Metres below the standing head: an orc stoops.
                    args.get(3)
                        .map(|a| num(Some(a), "drop"))
                        .transpose()?
                        .unwrap_or(0.0),
                ))),
                "face_view" => Setup::FaceView(Some((
                    FaceTarget::Figure(num(args.first(), "figure (0 = the avatar)")?),
                    num(args.get(1), "distance")?,
                    // Degrees the camera is swung round the head from straight ahead.
                    args.get(2)
                        .map(|a| num(Some(a), "angle"))
                        .transpose()?
                        .unwrap_or(0.0),
                    0.0,
                ))),
                "face_force" if args.first() == Some(&"off") => Setup::FaceForce(None),
                "face_force" if args.first().is_some_and(|a| a.parse::<f32>().is_err()) => {
                    let mut shapes = Vec::new();
                    for pair in args.chunks(2) {
                        let name = pair.first().ok_or("face_force <shape> <weight> ...")?;
                        shapes.push((name.to_string(), num(pair.get(1), "weight")?));
                    }
                    Setup::FaceShapes(shapes)
                }
                "face_force" => Setup::FaceForce(Some((
                    num(args.first(), "mouth")?,
                    num(args.get(1), "blink")?,
                ))),
                "face_say" => {
                    Setup::FaceSay(args.first().ok_or("face_say <speech tag>")?.to_string())
                }
                "face_head" => {
                    let (target, rest) = if args.first() == Some(&"unit") {
                        (FaceTarget::Unit(num(args.get(1), "unit id")?), args.get(2))
                    } else {
                        (
                            FaceTarget::Figure(num(args.first(), "figure (0 = the avatar)")?),
                            args.get(1),
                        )
                    };
                    let on = match rest.copied() {
                        None | Some("on") => true,
                        Some("off") => false,
                        Some(_) => return Err("face_head <figure> | unit <id> [on|off]".into()),
                    };
                    Setup::FaceHead(target, on)
                }
                "spawn" => Setup::Spawn(
                    num(args.first(), "unit")?,
                    num(args.get(1), "x")?,
                    num(args.get(2), "y")?,
                    num(args.get(3), "owner")?,
                    args.get(4).map_or(Ok(1), |n| num(Some(n), "count"))?,
                ),
                "scout" => Setup::Scout(only_target(args)?),
                "no_ai" => Setup::NoAi(only_target(args)?),
                "spell" => Setup::Spell(
                    num(args.first(), "spell")?,
                    only_target(args.get(1..).unwrap_or(&[]))?,
                ),
                // `setup order_attack OWNER building KIND [at X Y] [figures T ...]`: the
                // owner's figures attack a standing building of the kind (the command 0xFB8's
                // kind-2 order, COMBAT-01-14; the programme-side driver of the other side).
                // The building is the lowest-index one of the kind unless `at` names the cell it
                // must stand nearest; the attackers are the owner's figure nearest the building
                // unless `figures` names them (each a target: `figure N`, `$var`, `hero`, ...).
                "order_attack" => {
                    if args.get(1) != Some(&"building") {
                        return Err(
                            "order_attack OWNER building KIND [at X Y] [figures T ...]".into()
                        );
                    }
                    let owner: u16 = num(args.first(), "owner")?;
                    let kind: u8 = num(args.get(2), "kind")?;
                    let mut rest = args.get(3..).unwrap_or(&[]);
                    let mut at = None;
                    if rest.first() == Some(&"at") {
                        at = Some((num(rest.get(1), "x")?, num(rest.get(2), "y")?));
                        rest = rest.get(3..).unwrap_or(&[]);
                    }
                    let mut figures = Vec::new();
                    if rest.first() == Some(&"figure") || rest.first() == Some(&"figures") {
                        rest = rest.get(1..).unwrap_or(&[]);
                        if rest.is_empty() {
                            return Err("figures needs at least one target".into());
                        }
                        while !rest.is_empty() {
                            let (target, used) = target(rest)?;
                            figures.push(target);
                            rest = rest.get(used..).unwrap_or(&[]);
                        }
                    }
                    if !rest.is_empty() {
                        return Err(format!(
                            "unexpected '{}' after order_attack (at X Y, figures T ...)",
                            rest.first().copied().unwrap_or("")
                        ));
                    }
                    Setup::OrderAttack(owner, kind, at, figures)
                }
                // `setup claim OBJECT for OWNER`: the owner holds the monument or bindstone
                // outright (World::grant_monument — the fixture's stand-in for a claim the
                // scenario cannot walk to first).
                "claim" => {
                    let object: u16 = num(args.first(), "object")?;
                    if args.get(1) != Some(&"for") {
                        return Err("claim OBJECT for OWNER".into());
                    }
                    let owner: u16 = num(args.get(2), "owner")?;
                    Setup::Claim(object, owner)
                }
                // `setup release OBJECT for OWNER`: the holder gives the monument or bindstone
                // up (World::release_monument - the fixture's stand-in for the release button,
                // UI-01-118).
                "release" => {
                    let object: u16 = num(args.first(), "object")?;
                    if args.get(1) != Some(&"for") {
                        return Err("release OBJECT for OWNER".into());
                    }
                    Setup::Release(object, num(args.get(2), "owner")?)
                }
                // `setup bindstone OBJECT for OWNER`: the Bind of the bindstone's window for any
                // player, the fixture's stand-in for one who cannot walk to it.
                "bindstone" => {
                    let object: u16 = num(args.first(), "object")?;
                    if args.get(1) != Some(&"for") {
                        return Err("bindstone OBJECT for OWNER".into());
                    }
                    Setup::Bindstone(object, num(args.get(2), "owner")?)
                }
                // `monument_hit OBJECT AMOUNT`: a blow of AMOUNT on the stone (RTS-01-66).
                "monument_hit" => {
                    Setup::MonumentHit(num(args.first(), "object")?, num(args.get(1), "amount")?)
                }
                // `setup queue OBJECT N`: the slot's owner queues N workers there (the economy
                // handover proof: a taken monument's production comes with it).
                "queue" => {
                    Setup::QueueSlot(num(args.first(), "object")?, num(args.get(1), "workers")?)
                }
                "computer" => Setup::Computer(
                    num(args.first(), "owner")?,
                    num(args.get(1), "race")?,
                    num(args.get(2), "x")?,
                    num(args.get(3), "y")?,
                    args.get(4)
                        .and_then(|d| sf_ai::Difficulty::parse(d))
                        .ok_or("computer OWNER RACE X Y easy|medium|hard|extreme")?,
                ),
                // `setup aiwalk [difficulty]` (H15): the honest campaign player for the hero's
                // own owner; Hard unless named.
                "aiwalk" => Setup::AiWalk(
                    args.first()
                        .and_then(|d| sf_ai::Difficulty::parse(d))
                        .unwrap_or(sf_ai::Difficulty::Hard),
                ),
                "follow" => Setup::Follow(match args.first() {
                    Some(&"on") | Some(&"true") | Some(&"1") => true,
                    Some(&"off") | Some(&"false") | Some(&"0") => false,
                    _ => return Err("follow on|off".into()),
                }),
                "free_game" => Setup::FreeGame(match args.first() {
                    Some(&"on") => true,
                    Some(&"off") => false,
                    _ => return Err("free_game on|off".into()),
                }),
                "ripe_fields" => Setup::RipeFields,
                "notice" if !args.is_empty() => Setup::Notice(args.join(" ")),
                "kill" => Setup::Kill(if args.is_empty() {
                    None
                } else {
                    Some(only_target(args)?)
                }),
                "bindpoint" => Setup::BindPoint(num(args.first(), "x")?, num(args.get(1), "y")?),
                "bind" => Setup::Bind(num(args.first(), "x")?, num(args.get(1), "y")?),
                "block" => Setup::Block(
                    num(args.first(), "x0")?,
                    num(args.get(1), "y0")?,
                    num(args.get(2), "x1")?,
                    num(args.get(3), "y1")?,
                ),
                "end_game" => Setup::EndGame,
                "defeat" => Setup::Defeat,
                "win" => Setup::Win,
                "hud_sweep" => Setup::HudSweep,
                "reveal" => match args.first() {
                    Some(&"all") => Setup::Reveal(0),
                    other => Setup::Reveal(num(other, "radius or 'all'")?),
                },
                "fog" => match args.first() {
                    Some(&"off") => Setup::FogOff,
                    other => return Err(format!("fog takes off, got {other:?}")),
                },
                "script_reveal" => Setup::ScriptReveal(
                    num(args.first(), "x")?,
                    num(args.get(1), "y")?,
                    num(args.get(2), "range")?,
                ),
                "minimap_alert" => Setup::MinimapAlert(
                    num(args.first(), "x")?,
                    num(args.get(1), "y")?,
                    num(args.get(2), "type")?,
                ),
                "copper" => Setup::Copper(num(args.first(), "copper")?),
                "xp" => Setup::Xp(num(args.first(), "xp")?),
                "give" => Setup::Give(
                    num(args.first(), "item")?,
                    args.get(1).map_or(Ok(1), |_| num(args.get(1), "count"))?,
                ),
                "scroll" => Setup::Scroll(num(args.first(), "scroll item")?),
                "wear" => Setup::Wear(num(args.first(), "slot")?, num(args.get(1), "item")?),
                "wear_hero" => Setup::WearHero(
                    num(args.first(), "hero place")?,
                    num(args.get(1), "slot")?,
                    num(args.get(2), "item")?,
                ),
                "rune" => Setup::Rune(num(args.first(), "rune item")?),
                "item" => Setup::Item(
                    num(args.first(), "item")?,
                    args.get(1).map_or(Ok(1), |n| num(Some(n), "count"))?,
                ),
                "hero_level" => Setup::HeroLevel(num(args.first(), "level")?),
                "ability_points" => Setup::AbilityPoints(num(args.first(), "points")?),
                "hero_ability" => Setup::HeroAbility(
                    num(args.first(), "school")?,
                    num(args.get(1), "spec")?,
                    num(args.get(2), "level")?,
                ),
                "script_action" if !args.is_empty() => Setup::ScriptAction(args.join(" ")),
                "avatar_ability" => Setup::AvatarAbility(
                    num(args.first(), "school")?,
                    num(args.get(1), "spec")?,
                    num(args.get(2), "level")?,
                ),
                "stock" => Setup::Stock(
                    (*args.first().ok_or("stock GOOD N")?).to_string(),
                    num(args.get(1), "amount")?,
                    usize::from(args.get(2) == Some(&"dark")),
                ),
                "flag" => {
                    let name = (*args.first().ok_or("flag NAME on|off")?).to_string();
                    let on = match args.get(1) {
                        Some(&"on") | Some(&"true") | Some(&"1") => true,
                        Some(&"off") | Some(&"false") | Some(&"0") => false,
                        _ => return Err("flag NAME on|off".into()),
                    };
                    Setup::Flag(name, on)
                }
                // `setup variable NAME on|off`: the exact global name (SetGlobalFlagTrue's own).
                "variable" => {
                    let name = (*args.first().ok_or("variable NAME on|off")?).to_string();
                    let on = match args.get(1) {
                        Some(&"on") | Some(&"true") | Some(&"1") => true,
                        Some(&"off") | Some(&"false") | Some(&"0") => false,
                        _ => return Err("variable NAME on|off".into()),
                    };
                    Setup::Variable(name, on)
                }
                "player_flag" => {
                    let name = (*args.first().ok_or("player_flag NAME on|off")?).to_string();
                    let on = match args.get(1) {
                        Some(&"on") | Some(&"true") | Some(&"1") => true,
                        Some(&"off") | Some(&"false") | Some(&"0") => false,
                        _ => return Err("player_flag NAME on|off".into()),
                    };
                    Setup::PlayerFlag(name, on)
                }
                // `setup strike_npc NPC_ID`: the killing blow on the figure with this npc id.
                "strike_npc" => Setup::StrikeNpc(num(args.first(), "npc id")?),
                "select_monument" => Setup::SelectMonument(num(args.first(), "monument object")?),
                "select_building" => {
                    Setup::SelectBuilding(num::<u8>(args.first(), "building kind")?)
                }
                "army_level" => Setup::ArmyLevel(num::<u8>(args.first(), "level")?),
                "clock_watch" => Setup::ClockWatch,
                "counter" => Setup::Counter(
                    (*args.first().ok_or("counter NAME VALUE")?).to_string(),
                    num(args.get(1), "value")?,
                ),
                "points" => Setup::Points(
                    num(args.first(), "stat points")?,
                    num(args.get(1), "ability points")?,
                ),
                "memory" => Setup::Memory(
                    args.iter()
                        .map(|a| num(Some(a), "item"))
                        .collect::<Result<_, _>>()?,
                ),
                "learn_upgrade" => Setup::LearnUpgrade(num(args.first(), "upgrade")?),
                "producers" => Setup::Producers(num(args.first(), "workers")?),
                "queue_unit" => Setup::QueueUnit(
                    num(args.first(), "object")?,
                    num(args.get(1), "unit")?,
                    num(args.get(2), "count")?,
                ),
                // `setup object X Y KIND [ANGLE]`: `ChangeObject` on the map-object table.
                "object" => Setup::Object(
                    num(args.first(), "x")?,
                    num(args.get(1), "y")?,
                    num(args.get(2), "kind")?,
                    args.get(3).map(|_| num(args.get(3), "angle")).transpose()?,
                ),
                "empty_chest" => Setup::EmptyChest(num(args.first(), "x")?, num(args.get(1), "y")?),
                "cold_empty_chest" => {
                    Setup::ColdEmptyChest(num(args.first(), "x")?, num(args.get(1), "y")?)
                }
                "scenery_building" => Setup::SceneryBuilding(
                    num(args.first(), "kind")?,
                    num(args.get(1), "x")?,
                    num(args.get(2), "y")?,
                    args.get(3).map_or(Ok(0), |_| num(args.get(3), "angle"))?,
                ),
                // `deposit KIND X Y [AMOUNT]`: a resource object on a cell the map lacks one at
                // (Greyfell has no fish; an economy scenario places its own). RTS-01-23..-30.
                "deposit" => Setup::Deposit(
                    num(args.first(), "kind")?,
                    num(args.get(1), "x")?,
                    num(args.get(2), "y")?,
                    args.get(3)
                        .map(|_| num(args.get(3), "amount"))
                        .transpose()?,
                ),
                // `setup tutorial_state N`: n3358.lua's chain jumps to Tutorial#N (r68).
                "tutorial_state" => Setup::TutorialState(num(args.first(), "state number")?),
                "script_event" => Setup::ScriptEvent(PathBuf::from(
                    args.first().ok_or("script_event <fixture .lua>")?,
                )),
                other => return Err(format!("unknown setup '{other}'")),
            })
        }
        "note" => Op::Note(rest.join(" ")),
        "let" => {
            let name = rest.first().ok_or("let NAME = <target>")?;
            if rest.get(1) != Some(&"=") {
                return Err("let NAME = <target>".into());
            }
            Op::Let(
                (*name).to_string(),
                only_target(rest.get(2..).unwrap_or(&[]))?,
            )
        }
        "print" => Op::Print(rest.first().ok_or("print what?")?.to_string()),
        "keep" => match (rest.first(), rest.get(1), rest.get(2), rest.len()) {
            (Some(name), Some(path), None, 2) => Op::Keep((*name).to_string(), (*path).to_string()),
            (Some(name), Some(path), Some(&"except"), n) if n >= 4 => Op::KeepExcept(
                (*name).to_string(),
                (*path).to_string(),
                rest.get(3..)
                    .unwrap_or(&[])
                    .iter()
                    .map(|p| (*p).to_string())
                    .collect(),
            ),
            _ => return Err("keep NAME <path> [except PREFIX...]".into()),
        },
        "watch" => {
            let ticks: u64 = rest
                .first()
                .and_then(|s| s.parse().ok())
                .ok_or("watch N <path>...")?;
            let paths: Vec<String> = rest
                .get(1..)
                .unwrap_or(&[])
                .iter()
                .map(|p| (*p).to_string())
                .collect();
            if paths.is_empty() {
                return Err("watch N <path>...".into());
            }
            Op::Watch { ticks, paths }
        }
        other => return Err(format!("unknown verb '{other}'")),
    };
    Ok(Some(op))
}

/// The steps one live-session line stands for (`openforce run --serve`, `scenario/remote.rs`): the
/// scenario grammar's own parser, so a session accepts exactly the lines a `.scn` file does. A
/// blank line, a comment and a `set` line (a run setting, fixed at boot: it belongs in `hello`)
/// are refused, so a request never succeeds having done nothing.
pub fn parse_session_line(line: usize, raw: &str) -> Result<Vec<Step>, String> {
    let text = raw.split('#').next().unwrap_or("").trim();
    if text.is_empty() {
        return Err("an empty line is not a step".into());
    }
    let mut settings = Settings::default();
    let ops = parse_line(&mut settings, text).map_err(|e| format!("{e}: `{text}`"))?;
    if ops.iter().any(|op| matches!(op, Op::HandOver)) {
        return Err("`handover` ends a scenario file; a live session already has a driver".into());
    }
    if ops.is_empty() {
        return Err(format!(
            "`{text}` is a run setting, not a step (settings go in `hello`, before the game boots)"
        ));
    }
    Ok(ops
        .into_iter()
        .map(|op| Step {
            line,
            text: text.to_string(),
            op,
        })
        .collect())
}

impl Scenario {
    /// Parse a script. `name` is the scenario's name (the file stem).
    pub fn parse(name: &str, source: &str) -> Result<Scenario, String> {
        let mut settings = Settings::default();
        let mut steps = Vec::new();

        for (i, raw) in source.lines().enumerate() {
            let line = i + 1;
            let text = raw.split('#').next().unwrap_or("").trim();
            if text.is_empty() {
                continue;
            }
            match parse_line(&mut settings, text) {
                Ok(ops) => steps.extend(ops.into_iter().map(|op| Step {
                    line,
                    text: text.to_string(),
                    op,
                })),
                Err(e) => return Err(format!("{name}:{line}: {e}: `{text}`")),
            }
        }
        // `handover` is the last step: anything after it would never run.
        if let Some(after) = steps
            .iter()
            .position(|s| s.op == Op::HandOver)
            .and_then(|at| steps.get(at + 1))
        {
            return Err(format!(
                "{name}:{}: nothing runs after `handover`: `{}`",
                after.line, after.text
            ));
        }
        Ok(Scenario {
            name: name.to_string(),
            settings,
            steps,
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A live session's line is the scenario grammar's own; a `set` line, a blank one and a typo
    /// are refused instead of silently doing nothing.
    #[test]
    fn a_session_line_is_a_scenario_line() {
        let steps = parse_session_line(7, "repeat 3 key space  # comment").unwrap();
        assert_eq!(steps.len(), 3);
        assert!(steps
            .iter()
            .all(|s| s.line == 7 && s.text == "repeat 3 key space"));
        assert!(parse_session_line(1, "wait_until phase == InGame within 90s").is_ok());
        assert!(parse_session_line(1, "capture shot").is_ok());
        assert!(parse_session_line(1, "set window 800 600").is_err());
        assert!(parse_session_line(1, "   # only a comment").is_err());
        assert!(parse_session_line(1, "click nowhere").is_err());
    }

    /// round 26: `devmenu row TEXT` is the label-driven way to a menu row; the label may hold
    /// spaces, and a step without one is refused rather than silently doing nothing.
    #[test]
    fn a_devmenu_row_step_names_its_row() {
        let s = Scenario::parse(
            "t",
            "devmenu row Fog\ndevmenu row Fog of war\ndevmenu row > Give goods\n",
        )
        .unwrap();
        assert!(matches!(
            s.steps.first().map(|s| &s.op),
            Some(Op::DevMenuRow(w)) if w == "Fog"
        ));
        assert!(matches!(
            s.steps.get(1).map(|s| &s.op),
            Some(Op::DevMenuRow(w)) if w == "Fog of war"
        ));
        assert!(matches!(
            s.steps.get(2).map(|s| &s.op),
            Some(Op::DevMenuRow(w)) if w == "> Give goods"
        ));
        assert!(Scenario::parse("t", "devmenu row\n").is_err());
        assert!(Scenario::parse("t", "devmenu\n").is_err());
        // `keep ... except` names at least one prefix.
        let keep = Scenario::parse("t", "keep W fx except BuildingLightHuman@ Build@\n").unwrap();
        assert!(matches!(
            keep.steps.first().map(|s| &s.op),
            Some(Op::KeepExcept(n, p, xs))
                if n == "W" && p == "fx" && xs == &["BuildingLightHuman@", "Build@"]
        ));
        assert!(Scenario::parse("t", "keep W fx except\n").is_err());
    }

    /// Our `RENDER-01-83`: the ground's detail-normal level is a runtime step (the setting's own
    /// words without `set`), so a review can hold Off/Low/Medium/High on one view; a word the
    /// setting does not know is refused, and the `set` form stays the boot setting.
    #[test]
    fn the_surface_relief_level_is_a_runtime_step() {
        let s = Scenario::parse(
            "t",
            "normalmaps off\nnormalmaps low\nnormalmaps medium\nnormalmaps high\n",
        )
        .unwrap();
        let modes: Vec<_> = s
            .steps
            .iter()
            .map(|s| match &s.op {
                Op::NormalMaps(m) => Some(*m),
                _ => None,
            })
            .collect();
        assert_eq!(
            modes,
            vec![
                Some(sf_render::devtweak::NormalMaps::Off),
                Some(sf_render::devtweak::NormalMaps::Low),
                Some(sf_render::devtweak::NormalMaps::Medium),
                Some(sf_render::devtweak::NormalMaps::High),
            ]
        );
        // `xtune` (lane xgi38): a registry row by full or short name, on/off, or reset.
        let tune =
            Scenario::parse("t", "xtune xgi.gi off\nxtune bloom 0.2\nxtune reset\n").unwrap();
        let ops: Vec<_> = tune.steps.iter().map(|s| &s.op).collect();
        assert!(matches!(ops.first(), Some(Op::XTune(Some((n, v)))) if n == "xgi.gi" && *v == 0.0));
        assert!(
            matches!(ops.get(1), Some(Op::XTune(Some((n, v)))) if n == "xgi.bloom" && (*v - 0.2).abs() < 1e-6)
        );
        assert!(matches!(ops.get(2), Some(Op::XTune(None))));
        assert!(Scenario::parse("t", "xtune nothing 1\n").is_err());
        assert!(Scenario::parse("t", "xtune xgi.gi lots\n").is_err());
        assert!(Scenario::parse("t", "normalmaps brighter\n").is_err());
        assert!(Scenario::parse("t", "normalmaps\n").is_err());
        // `set normalmaps` is still the boot setting (it is not a step), and the plain word is
        // the runtime step that follows it.
        let boot = Scenario::parse("t", "set normalmaps medium\nnormalmaps high\n").unwrap();
        assert_eq!(
            boot.settings.normal_maps,
            Some(sf_render::devtweak::NormalMaps::Medium)
        );
        assert_eq!(boot.steps.len(), 1);
        assert!(matches!(
            boot.steps.first().map(|s| &s.op),
            Some(Op::NormalMaps(sf_render::devtweak::NormalMaps::High))
        ));
    }

    /// round 26: `body T` names a figure's drawn body whatever the pick says there; anything but
    /// a figure is refused, and a plain figure target stays the pick-checked one (TST-14).
    #[test]
    fn a_body_target_wraps_a_figure_target_only() {
        let s = Scenario::parse(
            "t",
            "move body figure $m\nclick body hero\nmove figure $m\n",
        )
        .unwrap();
        assert!(matches!(
            s.steps.first().map(|s| &s.op),
            Some(Op::Move(Target::Body(inner))) if **inner == Target::Var("m".into())
        ));
        assert!(matches!(
            s.steps.get(1).map(|s| &s.op),
            Some(Op::Click(Btn::Left, Target::Body(_)))
        ));
        assert!(matches!(
            s.steps.get(2).map(|s| &s.op),
            Some(Op::Move(Target::Var(_)))
        ));
        assert!(Scenario::parse("t", "move body cell 1 2\n").is_err());
        assert!(Scenario::parse("t", "move body\n").is_err());
    }

    /// r65 tools: `quicksave` and `load NAME` are steps; a load without exactly one name is refused.
    #[test]
    fn the_quicksave_and_load_verbs_parse() {
        let s = Scenario::parse("t", "quicksave\nload quick\nload Hero~start\n").unwrap();
        assert!(matches!(
            s.steps.first().map(|s| &s.op),
            Some(Op::Quicksave)
        ));
        assert!(matches!(s.steps.get(1).map(|s| &s.op), Some(Op::Load(n)) if n == "quick"));
        assert!(matches!(s.steps.get(2).map(|s| &s.op), Some(Op::Load(n)) if n == "Hero~start"));
        assert!(Scenario::parse("t", "load\n").is_err());
        assert!(Scenario::parse("t", "load a b\n").is_err());
    }

    /// mpfix26: `wait_until ... unless ...` parses; the abort condition is optional and a malformed
    /// one is refused, not ignored (a host's wait that would hide a dead joiner must be checked).
    #[test]
    fn a_wait_until_takes_an_unless_condition() {
        let s = Scenario::parse(
            "t",
            "wait_until mp.session.tick >= 320 within 600s unless mp.session.joiner_exit != -99\n\
             wait_until phase == InGame\n",
        )
        .unwrap();
        match s.steps.first().map(|s| &s.op) {
            Some(Op::WaitUntilUnless(cond, within, abort)) => {
                assert_eq!(cond.path, "mp.session.tick");
                assert!((within - 600.0).abs() < f32::EPSILON);
                assert_eq!(abort.path, "mp.session.joiner_exit");
                assert_eq!(abort.cmp, Cmp::Ne);
            }
            other => panic!("{other:?}"),
        }
        assert!(matches!(
            s.steps.get(1).map(|s| &s.op),
            Some(Op::WaitUntil(cond, _)) if cond.path == "phase"
        ));
        assert!(Scenario::parse("t", "wait_until phase == InGame unless\n").is_err());
        assert!(Scenario::parse(
            "t",
            "wait_until phase == InGame unless mp.session.joiner_exit\n"
        )
        .is_err());
    }

    #[test]
    fn a_script_parses_with_settings_comments_and_targets() {
        let s = Scenario::parse(
            "t",
            "set window 800 600\nset speed 4  # fast\n\nclick right nearest hostile\n\
             drag px 1 2 to figure 5\nwait_until hero.life > 3 within 20s\n\
             expect phase == InGame\nwait 30f\nsetup mana 500\nhold w 1.5s\nrclick rts Place(4)\n",
        )
        .unwrap();
        assert_eq!(s.settings.window, (800, 600));
        assert!((s.settings.speed - 4.0).abs() < f32::EPSILON);
        assert_eq!(s.steps.len(), 8);
        assert!(matches!(
            s.steps.first().map(|s| &s.op),
            Some(Op::Click(Btn::Right, Target::Nearest(Who::Hostile)))
        ));
        match s.steps.get(2).map(|s| &s.op) {
            Some(Op::WaitUntil(c, t)) => {
                assert_eq!(c.cmp, Cmp::Gt);
                assert!((t - 20.0).abs() < f32::EPSILON);
            }
            other => panic!("{other:?}"),
        }
    }

    /// `set mods DIR` names the run's mods root (`OPENFORCE_MODS_ROOT`); it needs a value.
    #[test]
    fn set_mods_names_the_runs_mods_root() {
        let s = Scenario::parse(
            "t",
            "set mods apps/openforce/scenarios/fixtures/mods_screen26\n",
        )
        .unwrap();
        assert_eq!(
            s.settings.mods.as_deref(),
            Some(std::path::Path::new(
                "apps/openforce/scenarios/fixtures/mods_screen26"
            ))
        );
        assert!(Scenario::parse("t", "set mods\n").is_err());
    }

    /// L3-10: `setup vip` sets the VIP flag on the avatar and `setup vip off` clears it again (the
    /// engine's `SetNoFightFlagFalse`); a word that is no flag is refused, not ignored (the setup
    /// used to swallow its arguments and always set the flag).
    #[test]
    fn the_vip_setup_takes_on_and_off() {
        let s = Scenario::parse(
            "t",
            "setup vip\nsetup vip on\nsetup vip off\nsetup vip no\nsetup vip 0\n",
        )
        .unwrap();
        let flags: Vec<bool> = s
            .steps
            .iter()
            .map(|step| match &step.op {
                Op::Setup(setup) => match setup {
                    Setup::Vip(on) => *on,
                    other => panic!("not a vip setup: {other:?}"),
                },
                other => panic!("not a setup: {other:?}"),
            })
            .collect();
        assert_eq!(flags, vec![true, true, false, false, false]);
        assert!(Scenario::parse("t", "setup vip maybe\n").is_err());
        assert!(Scenario::parse("t", "setup vip off please\n").is_err());
    }

    /// kb-r63c item 3: the attack fixture names its building (`at X Y`) and its attackers
    /// (`figures T ...`); the old form keeps its meaning (the kind's first building, the nearest
    /// figure).
    #[test]
    fn order_attack_names_the_building_and_the_figures() {
        let s = Scenario::parse(
            "t",
            "setup order_attack 1 building 32\n\
             setup order_attack 1 building 32 at 179 285\n\
             setup order_attack 2 building 75 at 100 200 figures figure 12 figure 13\n\
             setup order_attack 1 building 2 figures figure 3 hero\n",
        )
        .unwrap();
        let setups: Vec<&Setup> = s
            .steps
            .iter()
            .filter_map(|s| match &s.op {
                Op::Setup(setup) => Some(setup),
                _ => None,
            })
            .collect();
        assert_eq!(
            setups.first().map(|s| &**s),
            Some(&Setup::OrderAttack(1, 32, None, Vec::new())),
            "the old form still picks the kind's first building and the nearest figure"
        );
        assert_eq!(
            setups.get(1).map(|s| &**s),
            Some(&Setup::OrderAttack(1, 32, Some((179, 285)), Vec::new()))
        );
        assert_eq!(
            setups.get(2).map(|s| &**s),
            Some(&Setup::OrderAttack(
                2,
                75,
                Some((100, 200)),
                vec![Target::Figure(12), Target::Figure(13)]
            ))
        );
        assert_eq!(
            setups.get(3).map(|s| &**s),
            Some(&Setup::OrderAttack(
                1,
                2,
                None,
                vec![Target::Figure(3), Target::Hero]
            ))
        );
        // A word that is no target after the figures is refused, not ignored.
        assert!(
            Scenario::parse("t", "setup order_attack 1 building 32 figure 4 nonsense\n").is_err()
        );
    }

    #[test]
    fn trade_stack_by_item_names_both_sides() {
        let s = Scenario::parse(
            "t",
            "click trade stack sell item 2107\nclick trade stack buy item 783\n",
        )
        .unwrap();
        let targets: Vec<&Target> = s
            .steps
            .iter()
            .filter_map(|s| match &s.op {
                Op::Click(Btn::Left, target) => Some(target),
                _ => None,
            })
            .collect();
        assert_eq!(
            targets,
            vec![
                &Target::Trade("stack sell item 2107".to_string()),
                &Target::Trade("stack buy item 783".to_string()),
            ]
        );
    }

    /// The tutorial walk's fixtures parse into their setups.
    #[test]
    fn the_tutorial_walk_fixtures_parse() {
        let s = Scenario::parse(
            "t",
            "setup select_monument 1285\n\
             setup select_building 2\n\
             setup army_level 2\n\
             setup counter OrkCampItemCounter 2\n\
             setup points 0 0\n\
             setup memory 3211 3212\n\
             setup producers 3\n\
             setup queue_unit 1285 543 3\n",
        )
        .unwrap();
        let setups: Vec<&Setup> = s
            .steps
            .iter()
            .filter_map(|s| match &s.op {
                Op::Setup(setup) => Some(setup),
                _ => None,
            })
            .collect();
        assert_eq!(
            setups,
            vec![
                &Setup::SelectMonument(1285),
                &Setup::SelectBuilding(2),
                &Setup::ArmyLevel(2),
                &Setup::Counter("OrkCampItemCounter".into(), 2),
                &Setup::Points(0, 0),
                &Setup::Memory(vec![3211, 3212]),
                &Setup::Producers(3),
                &Setup::QueueUnit(1285, 543, 3),
            ]
        );
        assert!(Scenario::parse("t", "setup queue_unit 1285 543\n").is_err());
    }

    #[test]
    fn a_review_scenario_asks_for_borderless_fullscreen() {
        let s = Scenario::parse(
            "demo",
            "set windowmode borderless\nset window 1280 720\nwait 1s\n",
        )
        .unwrap();
        assert!(s.settings.fullscreen);
        // The fixed window size is kept for a windowed golden run.
        assert_eq!(s.settings.window, (1280, 720));
        let s = Scenario::parse("golden", "set window 1024 768\nwait 1s\n").unwrap();
        assert!(!s.settings.fullscreen);
    }

    #[test]
    fn a_bad_line_names_itself() {
        let e = Scenario::parse("t", "wait 1s\nclick nowhere\n").unwrap_err();
        assert!(e.starts_with("t:2:"), "{e}");
        let resized = Scenario::parse("t", "window 1920 1080\n").unwrap();
        assert!(matches!(
            resized.steps.first().map(|s| &s.op),
            Some(Op::Window(1920, 1080))
        ));
        assert!(Scenario::parse("t", "window 0 1080\n").is_err());
        let measured = Scenario::parse("t", "measure start\nmeasure army\n").unwrap();
        assert!(matches!(
            measured.steps.first().map(|s| &s.op),
            Some(Op::Measure(None))
        ));
        assert!(
            matches!(measured.steps.get(1).map(|s| &s.op), Some(Op::Measure(Some(n))) if n == "army")
        );
        assert!(Scenario::parse("t", "measure\n").is_err());
        assert!(Scenario::parse("t", "measure two words\n").is_err());
        let e = Scenario::parse("t", "key hyper\n").unwrap_err();
        assert!(e.contains("not a key"), "{e}");
    }
}
