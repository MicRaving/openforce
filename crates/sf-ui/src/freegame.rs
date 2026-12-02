// SPDX-License-Identifier: GPL-3.0-or-later
//! The free-game (skirmish) setup screen (`UI-01-66`): the original's multiplayer lobby panel
//! (`CUiMenuPreMulti`, Init `0x00981070`) used for a single game. Two pages on one screen:
//!
//! * **setup** (`cntLANHost`): the map list, the map preview (the map's `0x35` overview raster)
//!   and the game options (difficulty, creatures, unexplored areas);
//! * **stage** (`cntLANStage`): the player seats of the chosen map, the hero and start point of
//!   the human, the status of every other seat (computer player or closed), and Start Game.
//!
//! The rectangles are the engine's (read from the Init's control construction, UI-01-66 round
//! 3), and the options are the original's real drop-downs ([`crate::combo`]): in a single free
//! game the host page offers the difficulty (and, with add-on 2, the avatar choice), the stage
//! the start point; the multiplayer rows (team limit, creatures, unexplored) are not there. The
//! panel holds only the choices; the app turns a [`FreeGameSetup`] into a running game.

// Row and slot indices are checked against the vectors' lengths before use.
#![allow(clippy::indexing_slicing)]

use std::sync::Arc;

use sf_render::gpu::Frame;
use sf_render::hud::Rect;
use sf_render::R;

use crate::assets::{AssetLoader, Texture};
use crate::charcreate::{trio, BUTTON_FONT, GOLD, LABEL_FONT};
use crate::combo::{ComboArt, ComboBox, ENTRY_H};
use crate::skin::Skin;
use crate::text::{FontSet, UiStrings};
use crate::tree::{Kept, Painted, Tree};
use crate::viewport::{Viewport, CANVAS_HEIGHT, CANVAS_WIDTH};
use crate::widget::{Align, Button, ButtonSkins, Image, Label, Screen, Widget};

/// The screen's name: the root of its tree (`UiPreMulti`, the engine's lobby panel).
const SCREEN_NAME: &str = "UiPreMulti";
/// Rows of the map list that fit its rectangle (402 px / 20 px).
pub const LIST_ROWS: usize = 20;
const ROW_H: i32 = 20;
const LIST: (i32, i32, u32, u32) = (293, 225, 314, 402);
const SHOT: (i32, i32) = (659, 230);
const SHOT_SIZE: u32 = 230;
const INFO: (i32, i32, u32, u32) = (659, 468, 230, 174);
const STAGE_SHOT: (i32, i32) = (740, 375);
const STAGE_SHOT_SIZE: u32 = 200;
/// `cbDifficulty`'s box y (the header's baseline 597 plus 4, `0x0098837B..0x00988476`) and the
/// add-on 2 avatar row's.
const DIFFICULTY_BOX_Y: i32 = 601;
const AVATAR_BOX_Y: i32 = 481;
/// Where a seat's controller drop-down sits in the player grid (OURS): its right edge at the
/// status column's (862 + 76).
const SEAT_BOX_X: i32 = 789;
/// A lobby seat's team drop-down (the engine's `cbTeamColor` column, x 425; OURS: its width).
const TEAM_BOX_X: i32 = 425;
/// The network row's box (OURS: in the free space between the player limit and the add-on
/// rows of the settings column).
const NETWORK_BOX_Y: i32 = 300;
/// The lobby's chat: the lines' first baseline, how many show, and the field's place (OURS).
const CHAT_LINES: (i32, usize) = (468, 5);
const CHAT_FIELD: (i32, i32) = (266, 572);
/// About how many characters fit a 260 px summary line and a 190 px chat line (the label
/// font's average advance is near 7 px; long lines are wrapped at spaces).
const SUMMARY_CHARS: usize = 36;
/// The lobby summary's first line and how many it holds above [`CHAT_FIELD`].
const LOBBY_SUMMARY_TOP: i32 = 390;
const LOBBY_SUMMARY_LINES: usize = 9;
const CHAT_CHARS: usize = 27;

/// The LAN browser page (`cntLANClient`, UI-01-292): the client frame
/// `ui_bgr_multiplayer_client_border` (902 x 547) at the host page's setting (50, 162) and,
/// inside it, the engine's six columns of `sgLANClient` as (x, width) in canvas pixels. The
/// column x are the grid's own (the array the screen's builder passes to each cell); they sit
/// `BROWSER_X` inside the frame.
const BROWSER_FRAME: (i32, i32) = (50, 162);
const BROWSER_X: i32 = 8;
const BROWSER_WIDTH: u32 = 878;
const BROWSER_COLUMNS: [(i32, u32); 6] = [
    (8, 287),
    (295, 287),
    (582, 76),
    (658, 76),
    (734, 76),
    (810, 76),
];
/// The header's baseline, the first row's top and the rows that fit above the note.
const BROWSER_HEADER: i32 = 214;
const BROWSER_TOP: i32 = 230;
const BROWSER_ROWS: usize = 14;
/// The plain-words note's first baseline (below the result lines; the buttons are at y = 630).
const BROWSER_NOTE: i32 = 572;

/// The top of seat `i`'s grid row of `n`: a drop-down high each, 31 px apart, tighter for many
/// seats (the grid ends at the lower frame, y = 363).
fn seat_top(i: usize, n: usize) -> i32 {
    let pitch = if n <= 5 {
        31
    } else {
        (154 / i32::try_from(n - 1).unwrap_or(1)).max(20)
    };
    180 + i32::try_from(i).unwrap_or(0) * pitch
}

const WHITE: [u8; 3] = [255, 255, 255];
const GREY: [u8; 3] = [203, 203, 203];
/// The lobby's team colours (OURS: the engine's `cbTeamColor` boxes were not read): index 0
/// is no team, 1..=4 the teams.
const TEAM_COLOURS: [[u8; 3]; 5] = [
    [255, 255, 255],
    [110, 160, 255],
    [255, 110, 100],
    [120, 220, 120],
    [240, 210, 90],
];
/// Caption ink of the gold buttons.
const BLACK: [u8; 3] = [0, 0, 0];
/// A label of a control that cannot be used.
const DISABLED_LIGHT: [u8; 3] = [150, 140, 120];
/// How far above a label's baseline its 16-px rectangle starts (the widget centres a line in
/// its rectangle; the face's baseline sits 13 px below the rectangle's top).
const BASELINE_UP: i32 = 13;

/// The lobby's fourth level (OURS: the original's difficulty row has three, 0x1BC6..0x1BC8; the
/// owner asked for Easy, Medium, Hard and Extreme, H14). No engine string exists for it.
pub const EXTREME_LABEL: &str = "Extreme";

/// The hero-choice page's pictures (`ui_btn_multiplayer_avatar_01..10`).
const AVATAR_PICTURES: u32 = 10;
/// The hero-choice page's grid: five 78 x 79 pictures a row (the predefined panel's button
/// size, UI-01-21), centred, starting under the heading (baseline 90), the gap between them
/// (ours: the page's rectangles are not read).
const HERO_GRID: (u32, u32, u32, usize, i32) = (78, 79, 14, 5, 120);

/// A bracketed IPv6 address with its port longer than a line, cut after a `:` into pieces that
/// fit (OURS: unbroken it ran out of the lobby's panel); any other word stays whole.
fn address_pieces(word: &str, width: usize) -> Vec<&str> {
    let mut pieces = Vec::new();
    let mut rest = word;
    while word.starts_with('[') && rest.chars().count() > width {
        let cut = rest
            .char_indices()
            .take(width)
            .filter(|(_, c)| *c == ':')
            .last()
            .map(|(i, _)| i + 1);
        let Some(cut) = cut else {
            break;
        };
        let (head, tail) = rest.split_at(cut);
        pieces.push(head);
        rest = tail;
    }
    pieces.push(rest);
    pieces
}

/// Break `text` into lines of at most about `width` characters at spaces (its own line
/// breaks kept; a word longer than a line - a join code - stands alone on its line, an IPv6
/// address longer than a line is cut after its colons).
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let mut out = Vec::new();
    for paragraph in text.lines() {
        let mut line = String::new();
        for word in paragraph.split(' ') {
            for (n, piece) in address_pieces(word, width).into_iter().enumerate() {
                // A continuation piece never joins the line before it with a space.
                if !line.is_empty()
                    && (n > 0 || line.chars().count() + 1 + piece.chars().count() > width)
                {
                    out.push(std::mem::take(&mut line));
                }
                if !line.is_empty() {
                    line.push(' ');
                }
                line.push_str(piece);
            }
        }
        out.push(line);
    }
    out
}

/// `text` cut to at most `chars` characters (a long player name in a browser cell).
fn clip_chars(text: &str, chars: usize) -> String {
    if text.chars().count() <= chars {
        return text.to_string();
    }
    let mut out: String = text.chars().take(chars.saturating_sub(3)).collect();
    out.push_str("...");
    out
}

/// One player seat of a map: a start point of the map's `0x35` marker group (race label).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeatInfo {
    /// The race label (text ids 1048..1056: "Humans", "Elves", ...).
    pub label: String,
    /// The engine race (1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf).
    pub race: u8,
    /// The marker's map cell.
    pub cell: (u16, u16),
    /// Whether the label names one race (`false`: `race` is the human fallback).
    pub one_race: bool,
}

/// One map of the list.
#[derive(Clone, Debug)]
pub struct MapEntry {
    /// The file stem (`Coop_17_light`).
    pub stem: String,
    /// The list text.
    pub title: String,
    /// The map's side in cells.
    pub side: u16,
    /// The map's side of the war: the marker records' first tag (`Dark Side`, `Light Side`,
    /// `RPG`), the engine's "Faction" string.
    pub faction: String,
    /// The marker records' second tag, the engine's "LevelRange" string (`2 - 4`, `30`).
    pub level_range: String,
    pub seats: Vec<SeatInfo>,
    /// The `0x35` overview, RGBA 128 x 128; `None` for a map without one.
    pub preview: Option<Arc<Texture>>,
    /// Whether this is one of the free game's **coop** maps (see [`is_coop_map`]): the lobby opens
    /// its computer seats closed then (owner decision 11-20, UI-01-66 round 4).
    pub coop: bool,
}

/// Whether the map seats enough players for 2v2 (the lobby's team games): at least four
/// start markers. The lobby greys the team games it cannot seat.
pub fn seats_2v2(seats: &[SeatInfo]) -> bool {
    seats.len() >= 4
}

/// Whether a free-game map is one of the coop maps. The engine looks a map's name (without
/// `map\` and `.map`) up in table 2052 and falls back to platform **6666** for a map the table
/// does not list (lookup `0x0066CE80` -> `0x1A0A`); every `Coop_*` map runs `script\p6666\` (the
/// coop quests and the coop spawn system), while `LanFreeGame\Marketplace` (309) and
/// `LanFreeGame\Questplace` (310) are listed with their own platforms
/// (CAMPAIGN-01-03b, FREEGAME-01-02). So "runs the coop platform" is the data's own word for
/// "a coop map" - no file name is tested.
pub fn is_coop_map(map_stem: &str, tables: &sf_game::campaign::CampaignTables) -> bool {
    tables
        .platform_of_map(&format!("LanFreeGame\\{map_stem}"))
        .is_none()
}

/// The hero the hero step chose, as the lobby shows it on the left (`lbMaincharInfo`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HeroInfo {
    pub name: String,
    /// A second line: the level and the school, or - for an imported character - the last stats
    /// of its newest character save (NET-04).
    pub detail: String,
    /// The character save this hero joins from; `None` for a predefined template and the hero
    /// step's avatar.
    pub save: Option<String>,
}

impl HeroInfo {
    /// A hero with no character save behind it (a predefined template, the hero step's avatar).
    pub fn new(name: impl Into<String>, detail: impl Into<String>) -> Self {
        HeroInfo {
            name: name.into(),
            detail: detail.into(),
            save: None,
        }
    }
}

/// What a seat is in the game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SlotKind {
    /// The human player.
    Human,
    /// A true AI player (AI-01-27).
    Computer,
    /// Nobody plays this seat.
    Closed,
    /// Another player's seat, assigned by the LAN lobby (MP-01-19): `player` is the owner
    /// number the lobby gave it (1..n to the open seats in seat order).
    Remote { player: u8 },
}

/// The seat table and options the app starts from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FreeGameSetup {
    pub map_stem: String,
    /// Per seat of the map (same order as [`MapEntry::seats`]).
    pub slots: Vec<SlotKind>,
    /// 0 less, 1 normal, 2 more enemies (the engine's three, in the combo's order), 3 Extreme
    /// (ours): the computer players' level (AI-02-05: Easy, Medium, Hard, Extreme).
    pub difficulty: u8,
    /// The human's hero: empty for the avatar of the hero step, else a name under
    /// `figure_template\predefined\`.
    pub template: String,
}

/// What the LAN lobby shows on the stage page (MP-01-19): the shell owns the network, the
/// panel only draws what it is handed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LobbyView {
    /// Whether this screen hosts the lobby (the other side is joining it).
    pub hosting: bool,
    /// The player's own owner number (1..n); 0 before the lobby assigned one.
    pub me: u8,
    /// One row per seat: the remote player's name, or empty.
    pub names: Vec<String>,
    /// One row per seat: whether that seat's player is ready.
    pub ready: Vec<bool>,
    /// One row per seat: the seat's team (0 = none, the seat is its own clan; 1.. = a team),
    /// shown in the engine's `cbTeamColor` column (x 425).
    pub teams: Vec<u8>,
    /// The host's team limit (0 before the lobby named one).
    pub team_limit: u8,
    /// A line about the network: the join code, the router's kind, a refusal.
    pub notice: Option<String>,
    /// The chat's last lines, oldest first.
    pub chat: Vec<String>,
    /// The `waiting for <name>` line, when a peer still has to arrive or ready up.
    pub waiting: Option<String>,
    /// The map the lobby runs (the joiner shows the host's choice; the host its own).
    pub map_stem: Option<String>,
    /// One row per seat: the lobby's seat kind (0 open for a player, 1 computer, 2 closed).
    pub kinds: Vec<u8>,
    /// The code this side hands the other player (the host's join code, the joiner's answer
    /// code), when internet play made one: the Copy button puts it on the clipboard.
    pub code: Option<String>,
    /// Whether this player said it is ready (the joiner's Ready button shows the state).
    pub ready_me: bool,
}

/// How the free-game screen plays (OURS, MP-01-19): alone, over the LAN, or over the
/// internet (UPnP, STUN and the join code). The engine's LAN and single screens are one
/// panel here; the mode only enables the multiplayer controls.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum NetMode {
    #[default]
    Single,
    Lan,
    Internet,
}

impl NetMode {
    const ALL: [NetMode; 3] = [NetMode::Single, NetMode::Lan, NetMode::Internet];
}

/// The lobby's text fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    /// Where to join: `host:port`, or a join code (setup page, the engine's game-name box).
    Address,
    /// The lobby's password (setup page).
    Password,
    /// The chat line (stage page, in a lobby).
    Chat,
}

impl Field {
    fn index(self) -> usize {
        match self {
            Field::Address => 0,
            Field::Password => 1,
            Field::Chat => 2,
        }
    }

    /// The longest text a field takes.
    fn limit(self) -> usize {
        match self {
            Field::Address => 64,
            Field::Password => 32,
            Field::Chat => 120,
        }
    }
}

/// A game the LAN search found (the host's `Announce`), one row of the browser (UI-01-292).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FoundGame {
    pub name: String,
    pub map_stem: String,
    pub seats_used: u8,
    pub seats_total: u8,
    pub password: bool,
    /// The host's difficulty index (0 less, 1 normal, 2 more, 3 extreme): shown beside the map
    /// in the free game (`0x009902B0`'s three texts).
    pub difficulty: u8,
    /// The probe's round trip to this host, in milliseconds (the Ping column).
    pub ping_ms: u32,
    /// The host speaks this build's protocol. A game of another version is listed with the
    /// Status mark instead of a join (the engine's Status is its version check, UI-01-292).
    pub compatible: bool,
    /// `host:port`, what Join takes.
    pub addr: String,
}

/// What the screen asks of the app.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FreeGameEvent {
    /// Back to the main menu.
    Back,
    Start(FreeGameSetup),
    /// Host the selected map's lobby (MP-01-19); `password` empty for an open lobby.
    Host {
        password: String,
    },
    /// Join `target` (`host:port` or a join code) with `password`.
    Join {
        target: String,
        password: String,
    },
    /// Search the LAN for games.
    Refresh,
    /// The network mode changed (the app lists the versus maps of `map\lan` for a lobby).
    Network(NetMode),
    /// Put a seat in a team (0 = none).
    Team {
        seat: usize,
        team: u8,
    },
    /// The host changes a seat's kind (0 player, 1 computer, 2 closed).
    SeatKind {
        seat: usize,
        kind: u8,
    },
    /// The joiner's Ready button.
    Ready,
    /// A chat line to say.
    Chat(String),
    /// Put the lobby's code on the clipboard.
    CopyCode,
    /// The hero-choice page's Create button: open the creation screen.
    CreateHero,
    /// The lobby page was left (Cancel, Back, Escape): the app closes the lobby.
    LeaveLobby,
}

/// The drop-downs of the screen that can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combo {
    /// `cbDifficulty`: Enemies less / normal / more (and Extreme, ours).
    Difficulty,
    /// `m_cbAvatarSelection` (add-on 2): Imported / Ready-made.
    Avatar,
    /// `cbStartpoint`: the human's seat.
    Startpoint,
    /// A seat's controller in the player grid (ours): Computer / Closed (in a lobby, the
    /// host's Player / Computer / Closed).
    Seat(usize),
    /// The network mode (OURS): Single game / LAN / Internet.
    Network,
    /// A seat's team in a lobby (the engine's `cbTeamColor` column): none, Team 1..limit.
    Team(usize),
}

/// A click on a control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FreeGameAction {
    Back,
    Accept,
    Start,
    Cancel,
    SelectMap(usize),
    ScrollUp,
    ScrollDown,
    /// Open or close a drop-down.
    Box(Combo),
    /// Pick entry `n` of a drop-down (closes it).
    Pick(Combo, usize),
    /// A click outside the open list.
    CloseLists,
    Template,
    /// The stage's "predefined Avatar" button: the hero-choice page opens (`cntChooseChar`);
    /// on the page it goes back to the stage.
    ChooseHero,
    /// The hero-choice page's picture `n`: the predefined hero is picked and the stage returns.
    PickHero(usize),
    /// The setup page's "Create game" (`btCreateGame_LANClient`): host the selected map.
    Host,
    /// The setup page's "Join" (`btJoin_LANClient`): join the address field's target.
    Join,
    /// The setup page's "Refresh" (`btRefresh_LANClient`): search the LAN.
    Refresh,
    /// A click into a text field.
    Focus(Field),
    /// A click on found game `n`: its address goes into the address field; a second click on
    /// the picked row joins it (the engine's double click, UI-01-292).
    PickGame(usize),
    /// Open or close the LAN browser page (`cntLANClient`, UI-01-292).
    Browse,
    /// The joiner's Ready button (OURS: the engine's `cbStatus` box).
    Ready,
    /// The lobby's Copy-code button.
    CopyCode,
    /// The hero-choice page's Create button: the app opens the creation screen (`0x1975` "New
    /// Character", `UI-01-90`) and the created hero comes back as the stage's.
    CreateHero,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Setup,
    Stage,
    /// `cntChooseChar`: the hero choice the stage's "predefined Avatar" button opens.
    Hero,
    /// `cntLANClient`: the LAN browser (UI-01-292), the setup page's "Browse games".
    Browser,
}

/// The texts of the screen, resolved once.
#[derive(Clone, Debug, Default)]
struct Texts {
    title: String,
    settings: String,
    difficulty: String,
    /// The engine's three levels (0x1BC6..0x1BC8) and our fourth, Extreme (OURS: the original
    /// lobby has three; AI-02-05).
    levels: [String; 4],
    yes: String,
    phoenix: String,
    avatar_choice: String,
    /// Imported (the hero step's avatar) and Ready-made (a predefined hero), `0x1CE8`/`0x1CE9`.
    avatar_kinds: [String; 2],
    /// A seat's controller (OURS): Computer, Closed.
    seat_kinds: [String; 2],
    /// The lobby's ready mark beside a remote player's name (the engine's `cbStatus` shows
    /// READY; the caption's own text id was not read, ours spells it).
    ready: String,
    /// The lobby's team column word (OURS; the engine draws a colour box).
    team: String,
    startpoint: String,
    start: String,
    cancel: String,
    level: String,
    player_limit: String,
    game: String,
    password: String,
    player: String,
    /// The other heading captions `0x19A5`, `0x19A6` (Team) and `0x19A8` (r60).
    heads: [String; 3],
    join: String,
    create: String,
    refresh: String,
    main_character: String,
    /// The hero-choice page's heading (`0x196E` "Select predefined character", the stage
    /// button's own hint).
    choose: String,
    /// The multiplayer controls' words (OURS: the engine's LAN screens are DirectPlay's, these
    /// controls have no text ids): the network row, its three modes, the join field's label,
    /// the host's seat kinds, Ready / Not ready, Copy code, the chat field's label.
    network: String,
    net_modes: [String; 3],
    join_at: String,
    lobby_kinds: [String; 3],
    ready_button: [String; 2],
    copy_code: String,
    chat: String,
    /// The creation screen's button caption (`0x1975`, the pre-load screen's "New Character").
    new_character: String,
    /// The LAN browser's column headers (UI-01-292): "Game" 0x19A2, "Map" 0x19A3, "Player"
    /// 0x19A4, "Ping" 0x19A5, "Status" 0x1C31.
    browse_heads: [String; 5],
    /// The lock glyph 0x8D of a password game's cell (the engine's grid column 5).
    lock: String,
    /// The Status cell's two looks (OURS: the engine's is a mark, its preset pictures unread).
    status: [String; 2],
    /// The setup page's "Browse games" (OURS: the engine's pre-main choice walks these pages).
    browse: String,
    /// The plain words about the original's internet service (OURS, owner decision: the
    /// service is gone and the screen says so).
    browse_note: String,
}

struct Art {
    background: Skin,
    frame: Skin,
    frame_shade: Skin,
    settings_border: Skin,
    list_border: Skin,
    stage_border: Skin,
    info_border: Skin,
    box_: Skin,
    box_wide: Skin,
    name_field: Skin,
    combo: ComboArt,
    gold: Arc<ButtonSkins>,
    /// The player grid's column-heading buttons: `ui_btn_column_01` (Player, 287 wide), `_02`
    /// (the 76 wide ones) and `_03` (Startpoint, 361 wide; `_04` is wider than the Status slot).
    column: [Arc<ButtonSkins>; 3],
    back: Arc<ButtonSkins>,
    accept: Arc<ButtonSkins>,
    up: Arc<ButtonSkins>,
    down: Arc<ButtonSkins>,
    /// Hit areas that draw nothing.
    clear: Arc<ButtonSkins>,
    /// The hero-choice page's pictures (`ui_btn_multiplayer_avatar_%02d`, normal and pressed).
    avatar_pictures: Vec<[Skin; 2]>,
}

/// The free-game setup screen.
pub struct FreeGamePanel {
    art: Art,
    texts: Texts,
    maps: Vec<MapEntry>,
    templates: Vec<String>,
    /// The name and level of each template (from its `.des`), parallel to `templates`.
    template_info: Vec<HeroInfo>,
    /// The hero choice was opened first (the pre-load screen's "predefined" button): a pick or
    /// Back goes on to the map list, not to a stage.
    pick_first: bool,
    page: Page,
    selected: usize,
    scroll: usize,
    slots: Vec<SlotKind>,
    /// The LAN lobby's view, when one is open (MP-01-19): the shell pumps the network and
    /// hands the panel what it shows.
    lobby: Option<LobbyView>,
    /// The network mode (OURS, MP-01-19).
    net: NetMode,
    /// The text fields' contents (address, password, chat) and the focused one.
    fields: [String; 3],
    focus: Option<Field>,
    /// The LAN search's games.
    found: Vec<FoundGame>,
    /// The browser's picked row (the engine's selection; a second click joins it).
    picked: Option<usize>,
    /// A line about the network on the setup page (a search's result, a join's refusal, the
    /// first-run firewall notice).
    net_notice: Option<String>,
    difficulty: u8,
    /// The drop-down whose list is open.
    open: Option<Combo>,
    /// Add-on 2 is installed: its two rows (Phoenix features, avatar choice) are on the page.
    addon2: bool,
    /// The predefined hero chosen, `None` = the avatar of the hero step.
    template: Option<usize>,
    /// The character-save heroes the player can join with, beside the predefined ones: the
    /// last state of each hero the save folders hold (name and stats line). NET-04/FREEGAME-01-03:
    /// an imported hero joins with the file it was imported from.
    imported: Vec<HeroInfo>,
    /// The imported hero chosen (an index of [`FreeGamePanel::imported`]); `None` unless the
    /// player picked one on the hero-choice page.
    imported_pick: Option<usize>,
    hero: Option<HeroInfo>,
    /// The widget tree and its kept picture (UI-TREE-15): [`FreeGamePanel::rebuild`] builds the
    /// flat widget list from the state and the tree follows it through its setters, so a hover,
    /// a map pick or a chat line repaints only the nodes whose pixels change.
    kept: Kept<FreeGameAction>,
    /// The flat screen the tree last followed (the builder's output; no pointer events reach it).
    flat: Screen<FreeGameAction>,
    pointer: (i32, i32),
    next_tag: u32,
}

impl FreeGamePanel {
    /// Build the panel over the install's art. `maps` is the list in display order,
    /// `templates` the names under `figure_template\predefined\`.
    pub fn new(
        loader: &mut AssetLoader,
        strings: &UiStrings,
        addons: crate::AddOns,
        maps: Vec<MapEntry>,
        templates: Vec<String>,
    ) -> R<Self> {
        let bg = if addons.addon2 {
            "ui_bgr_pregame_addon2_bg"
        } else if addons.addon1 {
            "ui_bgr_pregame_addon_bg"
        } else {
            "ui_bgr_pregame_landscape_bg"
        };
        let scroll_arrow = |loader: &mut AssetLoader, dir: &str| -> R<Arc<ButtonSkins>> {
            let normal = Skin::load(loader, &format!("ui_btn_scrollbar_arrow_{dir}_default"))?;
            Ok(Arc::new(ButtonSkins {
                normal: normal.clone(),
                hover: None,
                pressed: Skin::load(loader, &format!("ui_btn_scrollbar_arrow_{dir}_pressed"))?,
                disabled: normal,
            }))
        };
        let art = Art {
            background: Skin::load(loader, bg)?,
            frame: Skin::load(loader, "ui_bgr_pregame_border")?,
            frame_shade: Skin::load(loader, "ui_bgr_pregame_border_transparency")?,
            settings_border: Skin::load(loader, "ui_bgr_multiplayer_client_border")?,
            list_border: Skin::load(loader, "ui_bgr_multiplayer_maplist_border")?,
            stage_border: Skin::load(loader, "ui_bgr_multiplayer_stage_border")?,
            info_border: Skin::load(loader, "ui_bgr_multiplayer_chatwindow")?,
            box_: Skin::load(loader, "ui_oth_dropdown_menu_border")?,
            name_field: Skin::load(loader, "ui_oth_pregame_name_field")?,
            box_wide: Skin::load(loader, "ui_oth_dropdown_menu_border_02")?,
            combo: ComboArt::load(loader)?,
            gold: trio(loader, "ui_btn_standardgold")?,
            column: {
                let mut pair = |n: u8| -> R<Arc<ButtonSkins>> {
                    let normal = Skin::load(loader, &format!("ui_btn_column_0{n}_default"))?;
                    Ok(Arc::new(ButtonSkins {
                        normal: normal.clone(),
                        hover: None,
                        pressed: Skin::load(loader, &format!("ui_btn_column_0{n}_pressed"))?,
                        disabled: normal,
                    }))
                };
                [pair(1)?, pair(2)?, pair(3)?]
            },
            back: trio(loader, "ui_btn_nav_back")?,
            accept: trio(loader, "ui_btn_nav_accept")?,
            up: scroll_arrow(loader, "up")?,
            down: scroll_arrow(loader, "down")?,
            clear: Arc::new(ButtonSkins {
                normal: Skin::default(),
                hover: None,
                pressed: Skin::default(),
                disabled: Skin::default(),
            }),
            avatar_pictures: (1..=AVATAR_PICTURES)
                .map(|n| -> R<[Skin; 2]> {
                    Ok([
                        Skin::load(loader, &format!("ui_btn_multiplayer_avatar_{n:02}"))?,
                        Skin::load(loader, &format!("ui_btn_multiplayer_avatar_{n:02}_pressed"))?,
                    ])
                })
                .collect::<R<Vec<_>>>()
                .unwrap_or_default(),
        };
        let s = |id: u16| strings.get(id);
        let texts = Texts {
            title: s(0x1BC0).to_uppercase(),
            settings: s(0x19C6),
            difficulty: s(0x1BC5),
            levels: [s(0x1BC6), s(0x1BC7), s(0x1BC8), EXTREME_LABEL.to_string()],
            yes: s(0x11D2),
            phoenix: s(0x1CE6),
            avatar_choice: s(0x1CE7),
            avatar_kinds: [s(0x1CE8), s(0x1CE9)],
            seat_kinds: ["Computer".to_string(), "Closed".to_string()],
            ready: "READY".to_string(),
            team: "Team".to_string(),
            startpoint: s(0x19A7),
            start: s(0x19A0),
            cancel: s(0x19A1),
            level: s(0x1149),
            player_limit: s(0x19C1),
            game: s(0x19BF),
            password: s(0x19C0),
            player: s(0x19A4),
            heads: [s(0x19A5), s(0x19A6), s(0x19A8)],
            join: s(0x1999),
            create: s(0x199A),
            refresh: s(0x1B10),
            main_character: s(0x1145),
            choose: s(0x196E).to_uppercase(),
            network: "Network".to_string(),
            net_modes: [
                "Single game".to_string(),
                "LAN".to_string(),
                "Internet".to_string(),
            ],
            join_at: "Join at".to_string(),
            lobby_kinds: [
                "Player".to_string(),
                "Computer".to_string(),
                "Closed".to_string(),
            ],
            ready_button: ["Ready".to_string(), "Not ready".to_string()],
            copy_code: "Copy code".to_string(),
            chat: "Chat".to_string(),
            new_character: s(0x1975),
            browse_heads: [s(0x19A2), s(0x19A3), s(0x19A4), s(0x19A5), s(0x1C31)],
            lock: "\u{8D}".to_string(),
            status: ["OK".to_string(), "differs".to_string()],
            browse: "Browse games".to_string(),
            browse_note: "The original's internet service is gone. This page lists the games on \
                          your local network; a game over the internet joins with the host's join \
                          code typed in the field, not from a list."
                .to_string(),
        };
        let mut panel = Self {
            art,
            texts,
            maps,
            templates,
            template_info: Vec::new(),
            pick_first: false,
            page: Page::Setup,
            selected: 0,
            scroll: 0,
            slots: Vec::new(),
            lobby: None,
            net: NetMode::Single,
            fields: Default::default(),
            focus: None,
            found: Vec::new(),
            picked: None,
            net_notice: None,
            difficulty: 1,
            open: None,
            addon2: addons.addon2,
            template: None,
            imported: Vec::new(),
            imported_pick: None,
            hero: None,
            kept: Kept::new(Tree::new(SCREEN_NAME)),
            flat: Screen::new(SCREEN_NAME),
            pointer: (-1, -1),
            next_tag: 0,
        };
        panel.reset_slots();
        panel.rebuild();
        Ok(panel)
    }

    /// The hero of the hero step: shown on the left, and the hero of the game until the
    /// "predefined Avatar" button picks a template.
    pub fn set_hero(&mut self, hero: Option<HeroInfo>) {
        self.hero = hero;
        self.template = None;
        self.imported_pick = None;
        self.rebuild();
    }

    /// Where the 3-D hero is laid over the stage (the lower frame's left): `Some` on the
    /// stage while the hero of the hero step is the chosen one.
    pub fn avatar_rect(&self) -> Option<Rect> {
        (self.page == Page::Stage && (self.template.is_some() || self.hero.is_some()))
            .then_some(Rect::new(64, 372, 190, 245))
    }

    /// Open on the hero choice (the pre-load screen's "predefined" button): a pick goes on to the
    /// map list.
    pub fn open_hero_choice(&mut self) {
        self.page = Page::Hero;
        self.pick_first = true;
        self.rebuild();
    }

    /// The name and level of each predefined template, in the order of the template list (the
    /// stage shows the picked one's lines).
    pub fn set_template_info(&mut self, info: Vec<HeroInfo>) {
        self.template_info = info;
        self.rebuild();
    }

    /// The character-save heroes that join beside the predefined ones (NET-04): each one's name
    /// and the stats line of its newest character save. The hero-choice page lists them after the
    /// predefined pictures; a pick is the stage's `Imported` hero.
    pub fn set_imported(&mut self, info: Vec<HeroInfo>) {
        self.imported = info;
        if self.imported_pick.is_some_and(|i| i >= self.imported.len()) {
            self.imported_pick = None;
        }
        self.rebuild();
    }

    /// The imported hero the stage joins with, when one was picked on the hero-choice page.
    pub fn imported_pick(&self) -> Option<usize> {
        self.imported_pick
    }

    /// Every imported character the page lists (NET-04), in its order.
    pub fn imported_all(&self) -> &[HeroInfo] {
        &self.imported
    }

    /// The picked imported hero's name and stats line.
    pub fn imported(&self) -> Option<&HeroInfo> {
        self.imported_pick.and_then(|i| self.imported.get(i))
    }

    /// Whether the hero-choice page was opened first (the pre-load screen's "predefined" button):
    /// a pick goes on to the map list, and Back leaves to it.
    pub fn pick_first(&self) -> bool {
        self.pick_first
    }

    /// The hero-choice page (`cntChooseChar`) is up.
    pub fn is_hero_choice(&self) -> bool {
        self.page == Page::Hero
    }

    /// The chosen predefined hero's template stem, when one is (the stage button's page picks
    /// it; the scenario probe reads it).
    pub fn template(&self) -> Option<&str> {
        self.template
            .and_then(|i| self.templates.get(i).map(String::as_str))
    }

    /// The flat widget list the tree follows (what the captures and the widget inventories
    /// read); the game draws and hits through [`FreeGamePanel::tree`].
    pub fn screen(&self) -> &Screen<FreeGameAction> {
        &self.flat
    }

    /// The widget tree.
    pub fn tree(&self) -> &Tree<FreeGameAction> {
        self.kept.tree()
    }

    /// The window-sized picture: the kept one with the damaged parts repainted.
    pub fn picture(&mut self, fonts: &FontSet, view: Viewport) -> R<Arc<Frame>> {
        self.kept.image(fonts, view)
    }

    /// What the last [`FreeGamePanel::picture`] did.
    pub fn last_painted(&self) -> Option<Painted> {
        self.kept.last_painted()
    }

    pub fn map_count(&self) -> usize {
        self.maps.len()
    }

    pub fn maps(&self) -> &[MapEntry] {
        &self.maps
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn is_stage(&self) -> bool {
        self.page == Page::Stage
    }

    /// The lobby's view, when one is open.
    pub fn lobby(&self) -> Option<&LobbyView> {
        self.lobby.as_ref()
    }

    /// Hand the panel what the lobby shows (the shell pumps the network, MP-01-19). The
    /// caller rebuilds the screen image (the panel holds no cache of its own).
    pub fn set_lobby(&mut self, view: LobbyView) {
        if self.lobby.as_ref() == Some(&view) {
            return;
        }
        self.lobby = Some(view);
        self.rebuild();
    }

    /// Close the lobby view (the session ended or the screen left it).
    pub fn clear_lobby(&mut self) {
        self.lobby = None;
        self.rebuild();
    }

    /// The network mode (OURS, MP-01-19).
    pub fn net_mode(&self) -> NetMode {
        self.net
    }

    /// Replace the map list (the app adds or drops the versus maps of `map\lan` with the
    /// network mode); the selection stays on its map when the new list holds it.
    pub fn set_maps(&mut self, maps: Vec<MapEntry>) {
        let stem = self.maps.get(self.selected).map(|m| m.stem.clone());
        self.maps = maps;
        self.selected = 0;
        self.scroll = 0;
        match stem {
            Some(stem) if self.select_stem(&stem) => {}
            _ => self.select_map(0),
        }
        self.rebuild();
    }

    /// A text field's content.
    pub fn field(&self, field: Field) -> &str {
        self.fields.get(field.index()).map_or("", String::as_str)
    }

    /// Set a text field (a scenario's preset, a paste).
    pub fn set_field(&mut self, field: Field, text: &str) {
        if let Some(slot) = self.fields.get_mut(field.index()) {
            *slot = text.chars().take(field.limit()).collect();
        }
        self.rebuild();
    }

    /// The focused text field.
    pub fn focus(&self) -> Option<Field> {
        self.focus
    }

    /// A typed character into the focused field (control characters are not text).
    pub fn text(&mut self, c: char) {
        let Some(field) = self.focus else {
            return;
        };
        if c.is_control() {
            return;
        }
        if let Some(slot) = self.fields.get_mut(field.index()) {
            if slot.chars().count() < field.limit() {
                slot.push(c);
            }
        }
        self.rebuild();
    }

    /// Backspace in the focused field.
    pub fn backspace(&mut self) {
        if let Some(slot) = self.focus.and_then(|f| self.fields.get_mut(f.index())) {
            slot.pop();
        }
        self.rebuild();
    }

    /// A paste into the focused field: the clipboard's first line, without its blanks at
    /// the ends.
    pub fn paste(&mut self, text: &str) {
        let line = text.lines().next().unwrap_or_default().trim();
        for c in line.chars() {
            self.text(c);
        }
    }

    /// The LAN search's games.
    pub fn set_found(&mut self, found: Vec<FoundGame>) {
        self.found = found;
        if self.picked.is_some_and(|n| n >= self.found.len()) {
            self.picked = None;
        }
        self.rebuild();
    }

    pub fn found(&self) -> &[FoundGame] {
        &self.found
    }

    /// The browser's picked row (the `mp.picked` probe and the screen's selection).
    pub fn picked(&self) -> Option<usize> {
        self.picked
    }

    /// Whether the LAN browser page is shown (`mp.page`).
    pub fn browsing(&self) -> bool {
        self.page == Page::Browser
    }

    /// The setup page's network line.
    pub fn set_net_notice(&mut self, notice: Option<String>) {
        self.net_notice = notice;
        self.rebuild();
    }

    pub fn net_notice(&self) -> Option<&str> {
        self.net_notice.as_deref()
    }

    /// Rewrite the seat table (the lobby says who sits where, MP-01-19): the rows and the
    /// drop-downs rebuild.
    pub fn set_slots(&mut self, slots: Vec<SlotKind>) {
        self.slots = slots;
        self.rebuild();
    }

    pub fn slots(&self) -> &[SlotKind] {
        &self.slots
    }

    pub fn difficulty(&self) -> u8 {
        self.difficulty
    }

    /// Pick a map by its list index (clamped); the seats reset to the default table.
    pub fn select_map(&mut self, index: usize) {
        if self.maps.is_empty() {
            return;
        }
        self.selected = index.min(self.maps.len() - 1);
        if self.selected < self.scroll {
            self.scroll = self.selected;
        } else if self.selected >= self.scroll + LIST_ROWS {
            self.scroll = self.selected + 1 - LIST_ROWS;
        }
        self.reset_slots();
        self.rebuild();
    }

    /// Pick the map with this file stem (case-insensitive); false when there is none.
    pub fn select_stem(&mut self, stem: &str) -> bool {
        match self
            .maps
            .iter()
            .position(|m| m.stem.eq_ignore_ascii_case(stem))
        {
            Some(i) => {
                self.select_map(i);
                true
            }
            None => false,
        }
    }

    /// Turn a seat between computer player and closed; the human's seat is not toggled.
    pub fn toggle_slot(&mut self, seat: usize) {
        let computers = self.computer_seats_offered();
        if let Some(kind) = self.slots.get_mut(seat) {
            *kind = match *kind {
                SlotKind::Computer => SlotKind::Closed,
                SlotKind::Closed if computers => SlotKind::Computer,
                SlotKind::Closed => SlotKind::Closed,
                SlotKind::Human => SlotKind::Human,
                // A remote seat belongs to its lobby player; the local screen never toggles it
                // (the lobby's own messages say who sits where, MP-01-19).
                SlotKind::Remote { .. } => *kind,
            };
            self.rebuild();
        }
    }

    /// Whether the selected map takes computer seats at all. Our computer player is a free-game
    /// player ([`sf_game::World::set_free_game`] refuses a platform the campaign tables list,
    /// AI-01-27), and a **listed** free-game map (`Marketplace` 309, `Questplace` 310) runs its
    /// own platform: a computer seat there would get an avatar and no brain. So only the coop
    /// maps (the unlisted ones, which run the free-game platform 6666) offer the seat
    /// (UI-01-133).
    pub fn computer_seats_offered(&self) -> bool {
        self.maps.get(self.selected).is_some_and(|m| m.coop)
    }

    /// The seat table and options as chosen.
    pub fn setup(&self) -> Option<FreeGameSetup> {
        let map = self.maps.get(self.selected)?;
        Some(FreeGameSetup {
            map_stem: map.stem.clone(),
            slots: self.slots.clone(),
            difficulty: self.difficulty,
            // Without a hero from the hero step or an imported character picked beside the
            // predefined ones (NET-04), the first predefined hero stands in.
            template: self
                .template
                .or((self.hero.is_none() && self.imported_pick.is_none()).then_some(0))
                .and_then(|i| self.templates.get(i))
                .cloned()
                .unwrap_or_default(),
        })
    }

    /// The default seat table: the first seat is the human, the second a computer player, the
    /// rest closed. On a **coop** map every other seat starts closed (owner decision 11-20,
    /// UI-01-66 round 4): the coop maps are built for players on one side - their seats stand
    /// 13 cells apart and share one stone deposit - so an enemy computer seat in one of them
    /// is a second enemy at the player's own door. The player may still open a seat as a
    /// computer player with its controller drop-down.
    fn reset_slots(&mut self) {
        let Some(map) = self.maps.get(self.selected) else {
            self.slots.clear();
            return;
        };
        self.slots = (0..map.seats.len())
            .map(|i| match i {
                0 => SlotKind::Human,
                // A listed map takes no computer seat at all (`computer_seats_offered`).
                _ => SlotKind::Closed,
            })
            .collect();
    }

    // ----- input ---------------------------------------------------------------------------

    pub fn pointer_move(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        self.kept.pointer(x, y, None);
    }

    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        self.kept.pointer(x, y, Some(true));
    }

    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<FreeGameEvent> {
        self.pointer = (x, y);
        let action = self.kept.pointer(x, y, Some(false))?;
        self.act(action)
    }

    /// Mouse wheel over the screen: positive scrolls the list down.
    pub fn wheel(&mut self, rows: i32) {
        if self.page == Page::Setup {
            self.scroll_by(rows);
        }
    }

    /// Up/Down move the map selection on the setup page, the picked game on the browser.
    pub fn step_selection(&mut self, delta: i32) {
        match self.page {
            Page::Setup if !self.maps.is_empty() => {
                let at = (self.selected as i32 + delta).clamp(0, self.maps.len() as i32 - 1);
                self.select_map(at as usize);
            }
            Page::Browser if !self.found.is_empty() => {
                let last = self.found.len() - 1;
                let at = match self.picked {
                    Some(n) => (n as i32 + delta).clamp(0, last as i32) as usize,
                    None => 0,
                };
                self.picked = Some(at);
                if let Some(game) = self.found.get(at) {
                    self.fields[Field::Address.index()] = game.addr.clone();
                }
                self.rebuild();
            }
            _ => {}
        }
    }

    /// Escape: an open list closes first; then the stage goes back to the setup page, the setup
    /// page to the menu.
    pub fn escape(&mut self) -> Option<FreeGameEvent> {
        if self.open.is_some() {
            return self.act(FreeGameAction::CloseLists);
        }
        if self.focus.take().is_some() {
            self.rebuild();
            return None;
        }
        self.act(match self.page {
            Page::Stage => FreeGameAction::Cancel,
            Page::Hero => FreeGameAction::ChooseHero,
            Page::Setup => FreeGameAction::Back,
            Page::Browser => FreeGameAction::Browse,
        })
    }

    /// Enter: the setup page goes on to the stage, the stage starts.
    pub fn enter(&mut self) -> Option<FreeGameEvent> {
        // Enter in a text field: the chat line is said, the address joins, the password is
        // done.
        match self.focus {
            Some(Field::Chat) => {
                let text = std::mem::take(&mut self.fields[Field::Chat.index()]);
                self.rebuild();
                return (!text.trim().is_empty()).then_some(FreeGameEvent::Chat(text));
            }
            Some(Field::Address) => return self.act(FreeGameAction::Join),
            Some(Field::Password) => {
                self.focus = None;
                self.rebuild();
                return None;
            }
            None => {}
        }
        self.act(match self.page {
            Page::Setup => FreeGameAction::Accept,
            Page::Stage => FreeGameAction::Start,
            Page::Hero => return None,
            Page::Browser => FreeGameAction::Join,
        })
    }

    /// Apply a control's action (also the entry point for tests and scripts).
    pub fn act(&mut self, action: FreeGameAction) -> Option<FreeGameEvent> {
        let mut event = None;
        if !matches!(action, FreeGameAction::Box(_)) {
            self.open = None;
        }
        if !matches!(action, FreeGameAction::Focus(_)) {
            self.focus = None;
        }
        let multiplayer = self.net != NetMode::Single;
        match action {
            FreeGameAction::Back if self.page == Page::Browser => self.page = Page::Setup,
            FreeGameAction::Back => event = Some(FreeGameEvent::Back),
            FreeGameAction::Accept => {
                if !self.maps.is_empty() {
                    self.page = Page::Stage;
                }
            }
            FreeGameAction::Cancel => {
                self.page = Page::Setup;
                if self.lobby.take().is_some() {
                    event = Some(FreeGameEvent::LeaveLobby);
                }
            }
            FreeGameAction::CloseLists => {}
            FreeGameAction::Box(which) => {
                self.open = (self.open != Some(which)).then_some(which);
            }
            FreeGameAction::Pick(which, n) => event = self.pick(which, n),
            FreeGameAction::Start => event = self.setup().map(FreeGameEvent::Start),
            FreeGameAction::Browse if multiplayer => {
                self.picked = None;
                self.page = if self.page == Page::Browser {
                    Page::Setup
                } else {
                    Page::Browser
                };
            }
            FreeGameAction::Browse => {}
            FreeGameAction::Host if self.page == Page::Browser => {
                // Create game: the map list's page hosts it (the engine's pre-main choice).
                self.page = Page::Setup;
            }
            FreeGameAction::Host if multiplayer && !self.maps.is_empty() => {
                event = Some(FreeGameEvent::Host {
                    password: self.field(Field::Password).to_string(),
                });
            }
            FreeGameAction::Join if multiplayer => {
                let target = self.field(Field::Address).trim().to_string();
                if target.is_empty() {
                    self.net_notice = Some(
                        "type the host's address (host:port) or join code, or pick a found game"
                            .to_string(),
                    );
                } else {
                    event = Some(FreeGameEvent::Join {
                        target,
                        password: self.field(Field::Password).to_string(),
                    });
                }
            }
            FreeGameAction::Refresh if multiplayer => event = Some(FreeGameEvent::Refresh),
            FreeGameAction::Host | FreeGameAction::Join | FreeGameAction::Refresh => {}
            FreeGameAction::Focus(field) => self.focus = Some(field),
            FreeGameAction::PickGame(n) => {
                let second = self.picked == Some(n);
                if let Some(game) = self.found.get(n) {
                    self.fields[Field::Address.index()] = game.addr.clone();
                    self.picked = Some(n);
                    if second && game.compatible {
                        // A second click joins (the engine's double click, UI-01-292); the first
                        // only picks the row and fills the address.
                        return self.act(FreeGameAction::Join);
                    }
                    if second {
                        self.net_notice = Some(
                            "that game runs a different version of OpenForce: both sides need the \
                             same one"
                                .to_string(),
                        );
                    }
                }
            }
            FreeGameAction::Ready => event = Some(FreeGameEvent::Ready),
            FreeGameAction::CopyCode => event = Some(FreeGameEvent::CopyCode),
            FreeGameAction::SelectMap(i) => {
                self.select_map(i);
                return None;
            }
            FreeGameAction::ScrollUp => self.scroll_by(-3),
            FreeGameAction::ScrollDown => self.scroll_by(3),
            FreeGameAction::Template => {
                // The avatar of the hero step (when there is one), then each predefined hero,
                // then each imported character save (NET-04): the stage's button cycles them.
                let total = self.templates.len() + self.imported.len();
                if total == 0 {
                    self.template = None;
                    self.imported_pick = None;
                } else {
                    // 0 = the hero step's avatar, 1..=templates = predefined, then imported.
                    let step = usize::from(self.hero.is_some());
                    let current = match (self.template, self.imported_pick) {
                        (Some(i), _) => Some(step + i),
                        (None, Some(i)) => Some(step + self.templates.len() + i),
                        (None, None) => None,
                    };
                    let next = match current {
                        None => Some(0),
                        Some(c) if c + 1 > total => None,
                        Some(c) => Some(c + 1),
                    };
                    self.select_slot(next);
                }
            }
            FreeGameAction::ChooseHero => {
                // The stage's button opens the hero choice; on the page it goes back.
                let back = if std::mem::take(&mut self.pick_first) {
                    Page::Setup
                } else {
                    Page::Stage
                };
                self.page = match self.page {
                    Page::Hero => back,
                    _ => Page::Hero,
                };
            }
            FreeGameAction::PickHero(n) => {
                if n < self.templates.len() {
                    self.template = Some(n);
                    self.imported_pick = None;
                } else if let Some(i) = n
                    .checked_sub(self.templates.len())
                    .filter(|i| *i < self.imported.len())
                {
                    // An imported hero: the stage plays it instead of any predefined one.
                    self.template = None;
                    self.imported_pick = Some(i);
                }
                self.page = if std::mem::take(&mut self.pick_first) {
                    Page::Setup
                } else {
                    Page::Stage
                };
            }
            FreeGameAction::CreateHero => event = Some(FreeGameEvent::CreateHero),
        }
        self.rebuild();
        event
    }

    /// Apply the pick of entry `n` of a drop-down.
    fn pick(&mut self, which: Combo, n: usize) -> Option<FreeGameEvent> {
        match which {
            Combo::Network => {
                let mode = NetMode::ALL.get(n).copied().unwrap_or_default();
                if mode == self.net {
                    return None;
                }
                self.net = mode;
                if mode == NetMode::Single {
                    self.found.clear();
                    self.net_notice = None;
                }
                return Some(FreeGameEvent::Network(mode));
            }
            Combo::Team(seat) => {
                return Some(FreeGameEvent::Team {
                    seat,
                    team: u8::try_from(n).unwrap_or(0),
                })
            }
            // In a lobby the host's seat controller is the lobby's kind (player, computer,
            // closed); the lobby's answer rewrites the rows.
            Combo::Seat(seat) if self.lobby.is_some() => {
                return Some(FreeGameEvent::SeatKind {
                    seat,
                    kind: u8::try_from(n.min(2)).unwrap_or(2),
                })
            }
            _ => {}
        }
        match which {
            Combo::Network | Combo::Team(_) => {}
            Combo::Difficulty => self.difficulty = u8::try_from(n.min(3)).unwrap_or(1),
            // Imported: the avatar of the hero step (when there is one); Ready-made: the first
            // predefined hero (the stage's button goes on through the others).
            Combo::Avatar => {
                self.imported_pick = None;
                self.template = match n {
                    0 => None,
                    _ if self.templates.is_empty() => None,
                    _ => Some(self.template.unwrap_or(0)),
                };
            }
            Combo::Startpoint => self.set_human_seat(n),
            Combo::Seat(seat) => self.set_controller(seat, n),
        }
        None
    }

    /// Whether the drop-down's list is open.
    pub fn open_combo(&self) -> Option<Combo> {
        self.open
    }

    /// Set a seat's controller from its drop-down entry: 0 computer player, 1 closed. The human's
    /// seat has no such choice.
    pub fn set_controller(&mut self, seat: usize, entry: usize) {
        let computers = self.computer_seats_offered();
        if let Some(kind) = self.slots.get_mut(seat) {
            if *kind != SlotKind::Human {
                *kind = if entry == 0 && computers {
                    SlotKind::Computer
                } else {
                    SlotKind::Closed
                };
            }
        }
    }

    fn scroll_by(&mut self, rows: i32) {
        let max = self.maps.len().saturating_sub(LIST_ROWS) as i32;
        self.scroll = (self.scroll as i32 + rows).clamp(0, max) as usize;
        self.rebuild();
    }

    /// The human moves to seat `to` (the start-point drop-down); the seat it leaves becomes a
    /// computer player, or stays closed when the seat it moves to was closed.
    pub fn set_human_seat(&mut self, to: usize) {
        let Some(&was) = self.slots.get(to) else {
            return;
        };
        let Some(at) = self.slots.iter().position(|k| *k == SlotKind::Human) else {
            return;
        };
        if at == to {
            return;
        }
        self.slots[at] = if was == SlotKind::Closed || !self.computer_seats_offered() {
            SlotKind::Closed
        } else {
            SlotKind::Computer
        };
        self.slots[to] = SlotKind::Human;
    }

    /// The seat of the human.
    pub fn human_seat(&self) -> Option<usize> {
        self.slots.iter().position(|k| *k == SlotKind::Human)
    }

    // ----- layout --------------------------------------------------------------------------

    fn tag(&mut self) -> u32 {
        self.next_tag += 1;
        self.next_tag
    }

    fn image(w: &mut Vec<Widget<FreeGameAction>>, name: &str, at: (i32, i32), skin: &Skin) {
        let (width, height) = skin.size();
        w.push(Widget::Image(Image {
            name: name.to_string(),
            rect: Rect::new(at.0, at.1, width, height),
            skin: skin.clone(),
        }));
    }

    /// A label whose **baseline** is at `base` (the engine's label `y` is the baseline: the
    /// option headers sit 4..5 px above their boxes, `UI-01-66`). The widget centres a line in
    /// its rectangle, so the rectangle is 16 px high and starts 13 px above the baseline.
    #[allow(clippy::too_many_arguments)]
    fn label(
        w: &mut Vec<Widget<FreeGameAction>>,
        name: &str,
        x: i32,
        base: i32,
        width: u32,
        text: impl Into<String>,
        align: Align,
        colour: [u8; 3],
    ) {
        w.push(Widget::Label(Label {
            name: name.to_string(),
            rect: Rect::new(x, base - BASELINE_UP, width, 16),
            text: text.into(),
            font: LABEL_FONT,
            align,
            colour,
        }));
    }

    /// One label per line, the first baseline at `base`.
    fn lines(
        w: &mut Vec<Widget<FreeGameAction>>,
        name: &str,
        at: (i32, i32),
        width: u32,
        text: &str,
        colour: [u8; 3],
    ) {
        for (i, line) in text.lines().enumerate() {
            Self::label(
                w,
                &format!("{name}{i}"),
                at.0,
                at.1 + i as i32 * 20,
                width,
                line,
                Align::Left,
                colour,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn button(
        &mut self,
        w: &mut Vec<Widget<FreeGameAction>>,
        name: &str,
        rect: Rect,
        skins: &Arc<ButtonSkins>,
        caption: impl Into<String>,
        action: FreeGameAction,
        enabled: bool,
    ) {
        let tag = self.tag();
        w.push(Widget::Button(Button {
            name: name.to_string(),
            rect,
            skins: Arc::clone(skins),
            caption: caption.into(),
            font: BUTTON_FONT,
            // The gold buttons' captions are black (the save window's, the lobby's).
            colour: BLACK,
            action,
            tag,
            enabled,
            hint: None,
        }));
    }

    /// The drop-downs that can be used on the current page: their identity, state, border
    /// picture and widget name, in the engine's places (UI-01-66 round 3).
    fn interactive(&self) -> Vec<(Combo, ComboBox, Skin, String)> {
        let mut out = Vec::new();
        match self.page {
            // The hero-choice page and the browser have no drop-downs.
            Page::Hero | Page::Browser => {}
            Page::Setup => {
                // `cbDifficulty` (90, 601, 149, 29): less, normal, more (`0x1BC6..0x1BC8`) and
                // our Extreme; the engine selects entry 1 first.
                out.push((
                    Combo::Difficulty,
                    ComboBox::new(
                        Rect::new(90, DIFFICULTY_BOX_Y, 149, ENTRY_H),
                        self.texts.levels.to_vec(),
                        usize::from(self.difficulty),
                    ),
                    self.art.box_.clone(),
                    "cbDifficulty".to_string(),
                ));
                // The network row (OURS, MP-01-19): Single game, LAN, Internet.
                out.push((
                    Combo::Network,
                    ComboBox::new(
                        Rect::new(90, NETWORK_BOX_Y, 149, ENTRY_H),
                        self.texts.net_modes.to_vec(),
                        NetMode::ALL
                            .iter()
                            .position(|m| *m == self.net)
                            .unwrap_or(0),
                    ),
                    self.art.box_.clone(),
                    "cbNetwork".to_string(),
                ));
                if self.addon2 {
                    // `m_cbAvatarSelection` (90, 481, 149, 29): Imported, Ready-made.
                    let ready_made = self.template.is_some() || self.hero.is_none();
                    out.push((
                        Combo::Avatar,
                        ComboBox::new(
                            Rect::new(90, AVATAR_BOX_Y, 149, ENTRY_H),
                            self.texts.avatar_kinds.to_vec(),
                            usize::from(ready_made),
                        ),
                        self.art.box_.clone(),
                        "cbAvatarSelection".to_string(),
                    ));
                }
            }
            Page::Stage if self.lobby.is_some() => self.lobby_combos(&mut out),
            Page::Stage => {
                // `cbStartpoint` (501, 113, 361, 29): the map's seats, the human's choice.
                if let Some(map) = self.maps.get(self.selected) {
                    out.push((
                        Combo::Startpoint,
                        ComboBox::new(
                            Rect::new(501, 113, 361, ENTRY_H),
                            map.seats.iter().map(|s| s.label.clone()).collect(),
                            self.human_seat().unwrap_or(0),
                        ),
                        self.art.box_wide.clone(),
                        "cbStartpoint".to_string(),
                    ));
                }
                let n = self.slots.len();
                for (i, kind) in self.slots.iter().enumerate() {
                    if *kind == SlotKind::Human || matches!(kind, SlotKind::Remote { .. }) {
                        continue;
                    }
                    out.push((
                        Combo::Seat(i),
                        ComboBox::new(
                            Rect::new(SEAT_BOX_X, seat_top(i, n), 149, ENTRY_H),
                            self.texts.seat_kinds.to_vec(),
                            usize::from(*kind == SlotKind::Closed),
                        ),
                        self.art.box_.clone(),
                        format!("cbSeat{i}"),
                    ));
                }
            }
        }
        for (which, combo, _, _) in &mut out {
            if self.open == Some(*which) {
                combo.open();
            }
        }
        out
    }

    /// The lobby's drop-downs on the stage (MP-01-19): the host's seat kinds (seats no joined
    /// player holds) and teams (its own seat and the computer seats); a joiner's own team.
    /// The start point is the lobby's seat order, so there is no `cbStartpoint` in a lobby.
    fn lobby_combos(&self, out: &mut Vec<(Combo, ComboBox, Skin, String)>) {
        let Some(lobby) = &self.lobby else {
            return;
        };
        let n = self.slots.len();
        let teams: Vec<String> = std::iter::once("-".to_string())
            .chain((1..=lobby.team_limit).map(|t| format!("{} {t}", self.texts.team)))
            .collect();
        for (i, kind) in self.slots.iter().enumerate() {
            let wire = lobby.kinds.get(i).copied().unwrap_or(2);
            let mine = *kind == SlotKind::Human;
            let taken = matches!(kind, SlotKind::Remote { .. });
            if lobby.hosting && !mine && !taken {
                out.push((
                    Combo::Seat(i),
                    ComboBox::new(
                        Rect::new(SEAT_BOX_X, seat_top(i, n), 149, ENTRY_H),
                        self.texts.lobby_kinds.to_vec(),
                        usize::from(wire.min(2)),
                    ),
                    self.art.box_.clone(),
                    format!("cbSeat{i}"),
                ));
            }
            let team_choice = if lobby.hosting {
                mine || wire == 1
            } else {
                mine
            };
            if team_choice && lobby.team_limit > 0 {
                out.push((
                    Combo::Team(i),
                    ComboBox::new(
                        Rect::new(TEAM_BOX_X, seat_top(i, n), 72, ENTRY_H),
                        teams.clone(),
                        usize::from(lobby.teams.get(i).copied().unwrap_or(0)).min(teams.len() - 1),
                    ),
                    self.art.box_.clone(),
                    format!("cbTeam{i}"),
                ));
            }
        }
    }

    /// A drop-down of the engine's place: the box (clickable when enabled), the list is added by
    /// [`Self::push_lists`].
    fn combo_box(
        &mut self,
        w: &mut Vec<Widget<FreeGameAction>>,
        combo: &ComboBox,
        border: &Skin,
        name: &str,
        which: Option<Combo>,
    ) {
        let tag = self.tag();
        let action = which.map_or(FreeGameAction::CloseLists, FreeGameAction::Box);
        combo.push_box(w, &self.art.combo, border, name, LABEL_FONT, action, tag);
    }

    /// A box the single game builds but cannot use (the engine's greyed drop-down).
    fn disabled_box(
        &mut self,
        w: &mut Vec<Widget<FreeGameAction>>,
        rect: Rect,
        border: &Skin,
        name: &str,
        value: &str,
    ) {
        let mut combo = ComboBox::new(rect, vec![value.to_string()], 0);
        combo.set_enabled(false);
        self.combo_box(w, &combo, border, name, None);
    }

    /// The open list, if any, over the rest of the screen.
    fn push_lists(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        let art = self.art.combo.clone();
        let mut tag = self.next_tag;
        for (which, combo, border, name) in self.interactive() {
            combo.push_list(
                w,
                &art,
                &border,
                &name,
                LABEL_FONT,
                FreeGameAction::CloseLists,
                |n| FreeGameAction::Pick(which, n),
                &mut || {
                    tag += 1;
                    tag
                },
            );
        }
        self.next_tag = tag;
    }

    /// Follow the state: the flat screen built from it goes into the tree through the setters,
    /// the pointer where it was.
    fn rebuild(&mut self) {
        let screen = self.legacy_screen();
        self.kept.tree_mut().sync_from_screen(&screen);
        self.flat = screen;
    }

    /// The flat screen of the state, one widget per control, the pointer where it was: what the
    /// tree follows, and the reference of the proofs (UI-TREE-06).
    pub fn legacy_screen(&mut self) -> Screen<FreeGameAction> {
        self.next_tag = 0;
        let mut w: Vec<Widget<FreeGameAction>> = Vec::new();
        let (bg, frame) = (self.art.background.clone(), self.art.frame.clone());
        w.push(Widget::Image(Image {
            name: "Background".into(),
            rect: Rect::new(0, 0, CANVAS_WIDTH, CANVAS_HEIGHT),
            skin: bg,
        }));
        Self::image(&mut w, "imgFrame", (11, 6), &frame);
        // `lbHeader_Main`: centred on the screen, baseline 26.
        Self::label(
            &mut w,
            "lbHeader_Main",
            0,
            26,
            CANVAS_WIDTH,
            self.texts.title.clone(),
            Align::Centre,
            GOLD,
        );
        match self.page {
            Page::Setup => self.build_setup(&mut w),
            Page::Stage => self.build_stage(&mut w),
            Page::Hero => self.build_hero(&mut w),
            Page::Browser => self.build_browser(&mut w),
        }
        // An open list draws over everything and takes the clicks first.
        self.push_lists(&mut w);
        let mut screen = Screen::new(SCREEN_NAME);
        let shade = self.art.frame_shade.clone();
        let (sw, sh) = shade.size();
        // The first widget is the background; the alpha pass of the frame follows it.
        let mut widgets = w.into_iter();
        if let Some(first) = widgets.next() {
            screen.push(first);
        }
        screen.push_veil(
            Image {
                name: "imgFrameShade".into(),
                rect: Rect::new(11, 6, sw, sh),
                skin: shade,
            },
            128,
        );
        for widget in widgets {
            screen.push(widget);
        }
        screen.pointer_move(self.pointer.0, self.pointer.1);
        screen
    }

    /// The hero's lines on the left (`lbMaincharInfo`): the name and the first line of its detail
    /// (the level and experience; the imported character's full stats line is on the
    /// hero-choice page, where the column is wide).
    fn hero_lines(&self, w: &mut Vec<Widget<FreeGameAction>>, at: (i32, i32), width: u32) {
        let (name, detail) = match (self.template, self.imported_pick) {
            // The picked template's name and level from its `.des` `[Character]` block.
            (Some(i), _) => self
                .template_info
                .get(i)
                .map_or((String::new(), String::new()), |h| {
                    (h.name.clone(), h.detail.clone())
                }),
            // An imported hero: its newest character save's name and level/experience line
            // (NET-04).
            (None, Some(i)) => self
                .imported
                .get(i)
                .map_or((String::new(), String::new()), |h| {
                    (h.name.clone(), h.detail.clone())
                }),
            (None, None) => self
                .hero
                .as_ref()
                .map_or((String::new(), String::new()), |h| {
                    (h.name.clone(), h.detail.clone())
                }),
        };
        let first = detail.lines().next().unwrap_or_default();
        let text = format!("{name}\n{first}");
        Self::lines(w, "lbMaincharInfo", at, width, &text, WHITE);
    }

    /// Pick the stage's avatar by its place in the cycling list: `None` = the hero step's avatar
    /// (when there is one), `1..=templates` = a predefined hero, then the imported characters.
    fn select_slot(&mut self, slot: Option<usize>) {
        self.template = None;
        self.imported_pick = None;
        let Some(slot) = slot else {
            return;
        };
        let step = usize::from(self.hero.is_some());
        let Some(index) = slot.checked_sub(step) else {
            return;
        };
        if index < self.templates.len() {
            self.template = Some(index);
        } else if let Some(imported) = index
            .checked_sub(self.templates.len())
            .filter(|i| *i < self.imported.len())
        {
            self.imported_pick = Some(imported);
        }
    }

    fn build_setup(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        let (settings, list) = (
            self.art.settings_border.clone(),
            self.art.list_border.clone(),
        );
        // The game name and the password (`cntLANHost` top: labels right-aligned to x = 347,
        // baselines 90 and 134, the name fields at x = 351): the single game has no use for them.
        // With a network mode (OURS, MP-01-19) they are the join target (`host:port` or a
        // join code) and the lobby's password.
        let multiplayer = self.net != NetMode::Single;
        let ink = if multiplayer { WHITE } else { DISABLED_LIGHT };
        let game_caption = if multiplayer {
            self.texts.join_at.clone()
        } else {
            self.texts.game.clone()
        };
        self.text_field(w, Field::Address, "Game_LANHost", (351, 67), multiplayer);
        self.text_field(
            w,
            Field::Password,
            "Password_LANHost",
            (351, 112),
            multiplayer,
        );
        Self::label(
            w,
            "lbSubHeaderGame",
            147,
            90,
            200,
            game_caption,
            Align::Right,
            ink,
        );
        Self::label(
            w,
            "lbSubHeaderPassword",
            147,
            134,
            200,
            self.texts.password.clone(),
            Align::Right,
            ink,
        );
        // The network row's header (OURS), above its box.
        Self::label(
            w,
            "lbSubHeaderNetwork",
            94,
            NETWORK_BOX_Y - 4,
            190,
            self.texts.network.clone(),
            Align::Left,
            WHITE,
        );
        Self::image(w, "imgBorderSettings_LANHost", (50, 162), &settings);
        Self::image(w, "imgBorderMap_LANHost", (279, 210), &list);
        // `lbSubHeader_LANHost`: centred on x = 501, baseline 185.
        Self::label(
            w,
            "lbSubHeader_LANHost",
            401,
            185,
            200,
            self.texts.settings.clone(),
            Align::Centre,
            GOLD,
        );
        let box_ = self.art.box_.clone();
        // `cbPlayerLimit_LANHost` (header 234, box 239): the single game's limit is disabled
        // (`0x0098E6A0`: `SetEnabled(0)` for a single free game). It shows the seats in play
        // (OURS: the original's single game has the human alone).
        let in_play = self
            .slots
            .iter()
            .filter(|k| **k != SlotKind::Closed)
            .count();
        Self::label(
            w,
            "lbSubHeaderPlayerLimit",
            94,
            234,
            190,
            self.texts.player_limit.clone(),
            Align::Left,
            DISABLED_LIGHT,
        );
        self.disabled_box(
            w,
            Rect::new(90, 239, 149, ENTRY_H),
            &box_,
            "cbPlayerLimit",
            &in_play.to_string(),
        );
        // The hero of the hero step (`lbMaincharInfo`, x = 94, baseline 482). With add-on 2 its
        // two rows take that place: ours moves the hero's lines under them.
        let hero_base = if self.addon2 { 553 } else { 482 };
        self.hero_lines(w, (94, hero_base), 190);
        if self.addon2 {
            // `m_cbPhoenixFeatures` (header 417, box 421; Yes first with the add-on): the add-on's
            // content switch is not applied by the game start yet, so the box is drawn disabled.
            Self::label(
                w,
                "lbSubHeaderPhoenixFeatures",
                94,
                417,
                190,
                self.texts.phoenix.clone(),
                Align::Left,
                DISABLED_LIGHT,
            );
            let yes = self.texts.yes.clone();
            self.disabled_box(
                w,
                Rect::new(90, 421, 149, ENTRY_H),
                &box_,
                "cbPhoenixFeatures",
                &yes,
            );
            // `m_cbAvatarSelection` (header 477, box 481): Imported (the hero step's avatar) or
            // Ready-made (a predefined hero).
            Self::label(
                w,
                "lbSubHeaderAvatarSelection",
                94,
                477,
                190,
                self.texts.avatar_choice.clone(),
                Align::Left,
                WHITE,
            );
        }
        // `cbDifficulty` (header 597, box 601): the free game's own row.
        Self::label(
            w,
            "lbSubHeaderDifficulty",
            94,
            597,
            190,
            self.texts.difficulty.clone(),
            Align::Left,
            WHITE,
        );
        for (which, combo, border, name) in self.interactive() {
            self.combo_box(w, &combo, &border, &name, Some(which));
        }
        // The map list.
        let clear = Arc::clone(&self.art.clear);
        for row in 0..LIST_ROWS {
            let idx = self.scroll + row;
            let Some(map) = self.maps.get(idx) else { break };
            let y = LIST.1 + row as i32 * ROW_H;
            let colour = if idx == self.selected { GOLD } else { WHITE };
            Self::label(
                w,
                &format!("lbxMap{row}"),
                LIST.0 + 4,
                y + 15,
                LIST.2 - 8,
                map.title.clone(),
                Align::Left,
                colour,
            );
            self.button(
                w,
                &format!("btMap{row}"),
                Rect::new(LIST.0, y, LIST.2, ROW_H as u32),
                &clear,
                "",
                FreeGameAction::SelectMap(idx),
                true,
            );
        }
        let (up, down) = (self.art.up.clone(), self.art.down.clone());
        let (uw, _) = up.normal.size();
        let (_, dh) = down.normal.size();
        self.button(
            w,
            "sbLANHostUp",
            Rect::new(LIST.0 + LIST.2 as i32 + 4, LIST.1, uw, up.normal.size().1),
            &up,
            "",
            FreeGameAction::ScrollUp,
            true,
        );
        self.button(
            w,
            "sbLANHostDown",
            Rect::new(
                LIST.0 + LIST.2 as i32 + 4,
                LIST.1 + LIST.3 as i32 - dh as i32,
                uw,
                dh,
            ),
            &down,
            "",
            FreeGameAction::ScrollDown,
            true,
        );
        // The preview and the info.
        if let Some(map) = self.maps.get(self.selected) {
            if let Some(tex) = &map.preview {
                let skin = Skin::from_texture(&map.stem, Arc::clone(tex), SHOT_SIZE, SHOT_SIZE);
                Self::image(w, "imgMapShot_LANHost", SHOT, &skin);
            }
            if !multiplayer {
                let text = self.info_text(map);
                Self::lines(
                    w,
                    "lbMapInfo_LANHost",
                    (INFO.0, INFO.1 + 14),
                    INFO.2,
                    &text,
                    GREY,
                );
            }
        }
        // The lobby's multiplayer buttons (`cntLANClient`, y = 630): join a game found by the
        // search, create (host) one, refresh the list. The single game uses none of them; a
        // network mode enables them (MP-01-19).
        let gold = Arc::clone(&self.art.gold);
        for (x, name, caption, action) in [
            (
                211,
                "btJoin_LANClient",
                self.texts.join.clone(),
                FreeGameAction::Join,
            ),
            (
                415,
                "btCreateGame_LANClient",
                self.texts.create.clone(),
                FreeGameAction::Host,
            ),
            (
                619,
                "btRefresh_LANClient",
                self.texts.refresh.clone(),
                FreeGameAction::Refresh,
            ),
            (
                823,
                "btBrowse_LANClient",
                self.texts.browse.clone(),
                FreeGameAction::Browse,
            ),
        ] {
            self.button(
                w,
                name,
                Rect::new(x, 630, 154, 32),
                &gold,
                caption,
                action,
                multiplayer,
            );
        }
        if multiplayer {
            self.found_games(w);
        }
        self.nav(w, true);
    }

    /// The LAN browser page (`cntLANClient`, UI-01-292): the client frame, the engine's six
    /// columns (Game, Map, Player, Ping, Status, the password lock), the search's rows, the
    /// address field for a direct join and the Join / Create game / Refresh buttons. The
    /// internet half of the original's screen has no service any more: the note says so in
    /// plain words and the join code goes into the address field.
    fn build_browser(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        let frame = self.art.settings_border.clone();
        Self::image(w, "imgBorderClient_LANClient", BROWSER_FRAME, &frame);
        Self::label(
            w,
            "lbHeader_LANClient",
            BROWSER_FRAME.0 + 16,
            BROWSER_FRAME.1 + 28,
            700,
            "Games on your local network".to_string(),
            Align::Left,
            GOLD,
        );
        // The direct-join field and the lobby password (the client page's own two boxes).
        self.text_field(w, Field::Address, "Game_LANClient", (351, 67), true);
        self.text_field(w, Field::Password, "Password_LANClient", (351, 112), true);
        Self::label(
            w,
            "lbSubHeaderGame_LANClient",
            147,
            90,
            200,
            self.texts.join_at.clone(),
            Align::Right,
            WHITE,
        );
        Self::label(
            w,
            "lbSubHeaderPassword_LANClient",
            147,
            134,
            200,
            self.texts.password.clone(),
            Align::Right,
            WHITE,
        );
        // The engine's five column headers (`0x19A2`, `0x19A3`, `0x19A4`, `0x19A5`, `0x1C31`);
        // the password column has none.
        for (i, (x, width)) in BROWSER_COLUMNS.iter().take(5).enumerate() {
            let Some(head) = self.texts.browse_heads.get(i) else {
                break;
            };
            Self::label(
                w,
                &format!("lbBrowserHead{i}"),
                BROWSER_FRAME.0 + BROWSER_X + *x,
                BROWSER_HEADER,
                *width - 4,
                head.clone(),
                Align::Left,
                GOLD,
            );
        }
        let clear = Arc::clone(&self.art.clear);
        let found = self.found.clone();
        let picked = self.picked;
        for (i, game) in found.iter().take(BROWSER_ROWS).enumerate() {
            let y = BROWSER_TOP + i as i32 * ROW_H;
            let ink = if picked == Some(i) { GOLD } else { WHITE };
            let level = self
                .texts
                .levels
                .get(usize::from(game.difficulty))
                .cloned()
                .unwrap_or_default();
            let cells = [
                clip_chars(&game.name, 36),
                clip_chars(&format!("{} - {level}", game.map_stem), 36),
                format!("{}/{}", game.seats_used, game.seats_total),
                format!("{} ms", game.ping_ms),
                self.texts.status[if game.compatible { 0 } else { 1 }].clone(),
                if game.password {
                    self.texts.lock.clone()
                } else {
                    String::new()
                },
            ];
            for (col, cell) in cells.iter().enumerate() {
                let Some(&(x, width)) = BROWSER_COLUMNS.get(col) else {
                    break;
                };
                let colour = match col {
                    4 if !game.compatible => GREY,
                    _ => ink,
                };
                Self::label(
                    w,
                    &format!("lbBrowser{col}_{i}"),
                    BROWSER_FRAME.0 + BROWSER_X + x,
                    y + 15,
                    width - 4,
                    cell.clone(),
                    Align::Left,
                    colour,
                );
            }
            self.button(
                w,
                &format!("btBrowser{i}"),
                Rect::new(BROWSER_FRAME.0 + BROWSER_X, y, BROWSER_WIDTH, ROW_H as u32),
                &clear,
                "",
                FreeGameAction::PickGame(i),
                true,
            );
        }
        let mut bottom = BROWSER_TOP + found.len().min(BROWSER_ROWS) as i32 * ROW_H + 8;
        if let Some(notice) = self.net_notice.clone() {
            for (n, line) in wrap(&notice, 96).into_iter().take(3).enumerate() {
                Self::label(
                    w,
                    &format!("lbBrowserNotice{n}"),
                    BROWSER_FRAME.0 + BROWSER_X + BROWSER_X,
                    bottom + 15,
                    860,
                    line,
                    Align::Left,
                    GREY,
                );
                bottom += 20;
            }
        }
        for (n, line) in wrap(&self.texts.browse_note, 96)
            .into_iter()
            .take(2)
            .enumerate()
        {
            Self::label(
                w,
                &format!("lbBrowserNote{n}"),
                BROWSER_FRAME.0 + BROWSER_X + BROWSER_X,
                BROWSER_NOTE + n as i32 * 20 + 15,
                860,
                line,
                Align::Left,
                GREY,
            );
        }
        // The page's buttons: Join the picked game, Create game (the map page), Refresh, and the
        // frame's own Back (the pre-main choice's, which returns to the setup page).
        let gold = Arc::clone(&self.art.gold);
        for (x, name, caption, action) in [
            (
                211,
                "btJoin_LANClientPage",
                self.texts.join.clone(),
                FreeGameAction::Join,
            ),
            (
                415,
                "btCreateGame_LANClientPage",
                self.texts.create.clone(),
                FreeGameAction::Host,
            ),
            (
                619,
                "btRefresh_LANClientPage",
                self.texts.refresh.clone(),
                FreeGameAction::Refresh,
            ),
        ] {
            self.button(
                w,
                name,
                Rect::new(x, 630, 154, 32),
                &gold,
                caption,
                action,
                true,
            );
        }
        self.nav(w, false);
    }

    /// The setup page's network lines (OURS, MP-01-19): the LAN search's games as rows a
    /// click puts into the join field, and the network line (a search's result, a join's
    /// refusal, the first-run firewall notice) - in the map info's place under the preview
    /// (the map list marks the chosen map).
    fn found_games(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        let clear = Arc::clone(&self.art.clear);
        let found = self.found.clone();
        let top = INFO.1;
        for (i, game) in found.iter().take(3).enumerate() {
            let y = top + i as i32 * ROW_H;
            let text = format!(
                "{} - {} ({}/{}){}",
                game.name,
                game.map_stem,
                game.seats_used,
                game.seats_total,
                if game.password { " *" } else { "" }
            );
            let colour = if self.field(Field::Address) == game.addr {
                GOLD
            } else {
                WHITE
            };
            Self::label(
                w,
                &format!("lbGame{i}"),
                INFO.0,
                y + 15,
                INFO.2,
                text,
                Align::Left,
                colour,
            );
            self.button(
                w,
                &format!("btGame{i}"),
                Rect::new(INFO.0, y, INFO.2, ROW_H as u32),
                &clear,
                "",
                FreeGameAction::PickGame(i),
                true,
            );
        }
        if let Some(notice) = self.net_notice.clone() {
            let room = 8 - found.len().min(3);
            let lines = wrap(&notice, 32).into_iter().take(room).collect::<Vec<_>>();
            let first = top + found.len().min(3) as i32 * ROW_H + 15;
            Self::lines(
                w,
                "lbNetNotice",
                (INFO.0, first),
                INFO.2,
                &lines.join("\n"),
                GREY,
            );
        }
    }

    /// A text field: the engine's name-field picture, the text (a password as stars) with a
    /// caret when focused, and a click area that focuses it.
    fn text_field(
        &mut self,
        w: &mut Vec<Widget<FreeGameAction>>,
        field: Field,
        name: &str,
        at: (i32, i32),
        enabled: bool,
    ) {
        let skin = self.art.name_field.clone();
        let (fw, fh) = skin.size();
        Self::image(w, &format!("img{name}"), at, &skin);
        if !enabled {
            return;
        }
        let text = self.field(field);
        let mut shown: String = if field == Field::Password {
            "*".repeat(text.chars().count())
        } else {
            text.to_string()
        };
        // The end of a long text stays in view.
        let room = (fw as usize / 8).max(8);
        let count = shown.chars().count();
        if count > room {
            shown = shown.chars().skip(count - room).collect();
        }
        if self.focus == Some(field) {
            shown.push('|');
        }
        Self::label(
            w,
            &format!("lb{name}"),
            at.0 + 8,
            at.1 + fh as i32 / 2 + 5,
            fw.saturating_sub(16),
            shown,
            Align::Left,
            WHITE,
        );
        let clear = Arc::clone(&self.art.clear);
        self.button(
            w,
            &format!("bt{name}"),
            Rect::new(at.0, at.1, fw, fh),
            &clear,
            "",
            FreeGameAction::Focus(field),
            true,
        );
    }

    /// The map's info: its name, its side of the war and its level range (the engine's
    /// "Faction %s, LevelRange %s", `0x00C064F0`).
    fn info_text(&self, map: &MapEntry) -> String {
        let mut text = map.title.clone();
        if !map.faction.is_empty() {
            text.push('\n');
            text.push_str(&map.faction);
        }
        if !map.level_range.is_empty() {
            text.push_str(&format!("\n{}: {}", self.texts.level, map.level_range));
        }
        text
    }

    fn nav(&mut self, w: &mut Vec<Widget<FreeGameAction>>, accept: bool) {
        let (back, ok) = (self.art.back.clone(), self.art.accept.clone());
        self.button(
            w,
            "btBack_Main",
            Rect::new(41, 674, 57, 50),
            &back,
            "",
            FreeGameAction::Back,
            true,
        );
        if accept {
            self.button(
                w,
                "btAccept_Main",
                Rect::new(897, 674, 57, 50),
                &ok,
                "",
                FreeGameAction::Accept,
                true,
            );
        }
    }

    fn build_stage(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        let (stage, info) = (self.art.stage_border.clone(), self.art.info_border.clone());
        Self::image(w, "imgBorderUpper_LANStage", (50, 61), &stage);
        Self::image(w, "imgBorderLower_LANStage", (51, 363), &info);
        let Some(map) = self.maps.get(self.selected).cloned() else {
            return;
        };
        // The human's row of controls.
        let gold = Arc::clone(&self.art.gold);
        // The "predefined Avatar" button (`btSelectPredefMainchar_LANStage`) is not drawn in the
        // single game (r60 owner order): the character screen before the stage chooses the hero
        // and the nav Back returns to it.
        let human = self.human_seat();
        let seat_name = human
            .and_then(|i| map.seats.get(i))
            .map_or(String::new(), |s| s.label.clone());
        // `cbTeamColor` and `cbStatus` (Ready) are multiplayer elements: the single game builds
        // them unusable (and the status one spills the frame at our scale), so r60 draws neither,
        // nor the Team column or the per-row READY text. `cbStartpoint` is the interactive box.
        // The player grid: the column headings (baseline 172) and one row per seat.
        // The engine's heading row is five `btHead_LANStage<n>` column buttons at y = 73,
        // 26 high, under the frame title (x = 62, 349, 425, 501, 862; the Player column 287 wide,
        // Startpoint 361, `0x19A4..0x19A8`): the single game shows the Player and Startpoint
        // columns (the others are multiplayer's), inert here.
        let [first, other, third] = self.art.column.clone();
        // Ping (`0x19A5`) and Team (`0x19A6`) head empty columns in the single game and are left out.
        let [_ping, _team, status] = self.texts.heads.clone();
        for (i, (x, width, skins, text)) in [
            (62, 287, first.clone(), self.texts.player.clone()),
            (501, 361, third.clone(), self.texts.startpoint.clone()),
            (862, 76, other.clone(), status),
        ]
        .into_iter()
        .enumerate()
        {
            self.button(
                w,
                &format!("btHead_LANStage{i}"),
                Rect::new(x, 73, width, 26),
                &skins,
                text,
                FreeGameAction::CloseLists,
                false,
            );
        }
        let n = map.seats.len();
        let mut player = 0;
        // The seats whose team is a drop-down (the lobby's own choices).
        let combo_seats: Vec<usize> = self
            .interactive()
            .iter()
            .filter_map(|(which, ..)| match which {
                Combo::Team(i) => Some(*i),
                _ => None,
            })
            .collect();
        for (i, seat) in map.seats.iter().enumerate() {
            let base = seat_top(i, n) + 20;
            let kind = self.slots.get(i).copied().unwrap_or(SlotKind::Closed);
            let name_of = |i: usize| {
                self.lobby
                    .as_ref()
                    .and_then(|l| l.names.get(i))
                    .cloned()
                    .unwrap_or_default()
            };
            let who = match kind {
                SlotKind::Human => {
                    player += 1;
                    // In a lobby the local player's row carries its name (MP-01-19).
                    let name = name_of(i);
                    let ready = self
                        .lobby
                        .as_ref()
                        .and_then(|l| l.ready.get(i).copied())
                        .unwrap_or(false);
                    if self.lobby.is_some() && !name.is_empty() && ready {
                        format!("{name} ({})", self.texts.ready)
                    } else if self.lobby.is_some() && !name.is_empty() {
                        name
                    } else {
                        format!("{} {player}", self.texts.player)
                    }
                }
                SlotKind::Computer => self.texts.seat_kinds[0].clone(),
                // A lobby's open seat nobody took yet.
                SlotKind::Closed
                    if self
                        .lobby
                        .as_ref()
                        .is_some_and(|l| l.kinds.get(i) == Some(&0)) =>
                {
                    "(open)".to_string()
                }
                SlotKind::Closed => "-".to_string(),
                SlotKind::Remote { .. } => {
                    let name = name_of(i);
                    let ready = self
                        .lobby
                        .as_ref()
                        .and_then(|l| l.ready.get(i).copied())
                        .unwrap_or(false);
                    if name.is_empty() {
                        "-".to_string()
                    } else if ready {
                        format!("{name} ({})", self.texts.ready)
                    } else {
                        name
                    }
                }
            };
            let colour = if kind == SlotKind::Closed {
                GREY
            } else {
                WHITE
            };
            Self::label(
                w,
                &format!("lbRow{i}"),
                65,
                base,
                300,
                who,
                Align::Left,
                colour,
            );
            Self::label(
                w,
                &format!("lbSeat{i}"),
                501,
                base,
                SEAT_BOX_X as u32 - 501 - 8,
                seat.label.clone(),
                Align::Left,
                colour,
            );
            let team_box = combo_seats.contains(&i);
            if let Some(lobby) = self.lobby.as_ref().filter(|_| !team_box) {
                // The lobby's team column (the engine's `cbTeamColor` at x 425, MP-01-19).
                let team = lobby.teams.get(i).copied().unwrap_or(0);
                let text = if team == 0 || kind == SlotKind::Closed {
                    "-".to_string()
                } else {
                    format!("{} {team}", self.texts.team)
                };
                Self::label(
                    w,
                    &format!("lbTeam{i}"),
                    425,
                    base,
                    70,
                    text,
                    Align::Left,
                    TEAM_COLOURS
                        .get(usize::from(team))
                        .copied()
                        .unwrap_or(WHITE),
                );
            }
        }
        // The drop-downs of the grid: the human's start point and each seat's controller.
        for (which, combo, border, name) in self.interactive() {
            self.combo_box(w, &combo, &border, &name, Some(which));
        }
        // The lower frame: the hero on the left, the game's summary beside it; the map picture
        // at the right.
        Self::label(
            w,
            "lbMainChar",
            270,
            392,
            250,
            self.texts.main_character.clone(),
            Align::Left,
            GOLD,
        );
        self.hero_lines(w, (270, 420), 190);
        let mut summary = format!(
            "{}\n{}: {}\n{}: {}",
            self.info_text(&map),
            self.texts.difficulty,
            self.texts.levels[usize::from(self.difficulty.min(3))],
            self.texts.startpoint,
            seat_name,
        );
        if let Some(lobby) = self.lobby.clone() {
            // The lobby's own lines (MP-01-19): the role and the map, the team limit, the
            // waiting line and the network notice (the join code, the router, a refusal),
            // wrapped to the column; the chat has its own column under the hero.
            let mut lines = vec![
                format!(
                    "{} - {}",
                    if lobby.hosting { "Hosting" } else { "Joined" },
                    lobby.map_stem.clone().unwrap_or_default()
                ),
                format!(
                    "{}: {}",
                    self.texts.difficulty,
                    self.texts.levels[usize::from(self.difficulty.min(3))]
                ),
            ];
            if lobby.team_limit > 0 {
                lines.push(format!("{}s: {}", self.texts.team, lobby.team_limit));
            }
            if let Some(waiting) = &lobby.waiting {
                lines.extend(wrap(waiting, SUMMARY_CHARS));
            }
            if let Some(notice) = &lobby.notice {
                lines.extend(wrap(notice, SUMMARY_CHARS));
            }
            lines.truncate(LOBBY_SUMMARY_LINES);
            summary = lines.join("\n");
            let mut chat: Vec<String> = lobby
                .chat
                .iter()
                .flat_map(|line| wrap(line, CHAT_CHARS))
                .collect();
            let skip = chat.len().saturating_sub(CHAT_LINES.1);
            chat.drain(..skip);
            Self::lines(
                w,
                "lbChat",
                (270, CHAT_LINES.0),
                190,
                &chat.join("\n"),
                GREY,
            );
            Self::label(
                w,
                "lbChatHeader",
                CHAT_FIELD.0 - 60,
                CHAT_FIELD.1 + 20,
                56,
                self.texts.chat.clone(),
                Align::Right,
                WHITE,
            );
            self.text_field(w, Field::Chat, "Chat_LANStage", CHAT_FIELD, true);
            // The joiner's Ready toggle (the engine's `cbStatus`); the host is ready by
            // being the host. The code's Copy button when internet play made one.
            if !lobby.hosting {
                let caption = self.texts.ready_button[usize::from(lobby.ready_me)].clone();
                self.button(
                    w,
                    "btReady_LANStage",
                    Rect::new(213, 631, 154, 32),
                    &gold,
                    caption,
                    FreeGameAction::Ready,
                    lobby.me != 0,
                );
            }
            if lobby.code.is_some() {
                let caption = self.texts.copy_code.clone();
                self.button(
                    w,
                    "btCopyCode_LANStage",
                    Rect::new(52, 631, 154, 32),
                    &gold,
                    caption,
                    FreeGameAction::CopyCode,
                    true,
                );
            }
        }
        // The lobby's lines start at the lower frame's top so that they end above the chat
        // field under them.
        let top = if self.lobby.is_some() {
            LOBBY_SUMMARY_TOP
        } else {
            420
        };
        Self::lines(w, "lbSummary", (470, top), 260, &summary, WHITE);
        if let Some(tex) = &map.preview {
            let skin =
                Skin::from_texture(&map.stem, Arc::clone(tex), STAGE_SHOT_SIZE, STAGE_SHOT_SIZE);
            Self::image(w, "imgMapShot_LANStage", STAGE_SHOT, &skin);
        }
        let (start, cancel) = (self.texts.start.clone(), self.texts.cancel.clone());
        // In a lobby only the host starts (MP-01-19).
        let can_start = self.lobby.as_ref().is_none_or(|l| l.hosting);
        self.button(
            w,
            "btStartGame_LANStage",
            Rect::new(374, 631, 154, 32),
            &gold,
            start,
            FreeGameAction::Start,
            can_start,
        );
        self.button(
            w,
            "btCancelGame_LANStage",
            Rect::new(535, 631, 154, 32),
            &gold,
            cancel,
            FreeGameAction::Cancel,
            true,
        );
        self.nav(w, false);
    }

    /// The hero-choice page (`cntChooseChar`): the predefined heroes as picture buttons
    /// (`btChoose_ChooseChar%u`, the `ui_btn_multiplayer_avatar_%02d` pictures; the picked one
    /// shows its pressed face, as the SotP side toggles do), the imported character saves beside
    /// them (NET-04: the same grid, the same pictures), the picked name and its stats line under
    /// the grid, Create (`0x1975`, the creation screen) and Back to the stage. The page's own
    /// rectangles are not read: the grid is ours, the button size is the predefined panel's
    /// (UI-01-21).
    fn build_hero(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        Self::label(
            w,
            "lbSubHeader_ChooseChar",
            0,
            90,
            CANVAS_WIDTH,
            self.texts.choose.clone(),
            Align::Centre,
            GOLD,
        );
        let (bw, bh, gap, per_row, top) = HERO_GRID;
        let gap_i = i32::from(gap as u16);
        let row_w = per_row as i32 * bw as i32 + (per_row as i32 - 1) * gap_i;
        let x0 = (CANVAS_WIDTH as i32 - row_w) / 2;
        let pictures = self.art.avatar_pictures.clone();
        let gold = Arc::clone(&self.art.gold);
        let picked_template = self.template;
        let picked_imported = self.imported_pick;
        let templates = self.templates.clone();
        let imported = self.imported.clone();
        // The predefined heroes first, then the imported characters: one grid, its pictures
        // repeating (a character save has no picture of its own).
        let entries = templates.len() + imported.len();
        for i in 0..entries {
            let (col, row) = (i as i32 % per_row as i32, i as i32 / per_row as i32);
            let rect = Rect::new(
                x0 + col * (bw as i32 + gap_i),
                top + row * (bh as i32 + gap_i),
                bw,
                bh,
            );
            // The chosen hero shows its pressed picture (the SotP side toggles' rule).
            let picked = picked_template == Some(i)
                || picked_imported.map(|j| templates.len() + j) == Some(i);
            let skins = Arc::new(match pictures.get(i % pictures.len().max(1)) {
                Some(pair) => ButtonSkins {
                    normal: if picked {
                        pair[1].clone()
                    } else {
                        pair[0].clone()
                    },
                    hover: None,
                    pressed: pair[1].clone(),
                    disabled: pair[0].clone(),
                },
                None => (*gold).clone(),
            });
            let caption = if pictures.is_empty() {
                match i.checked_sub(templates.len()) {
                    Some(j) => imported.get(j).map(|h| h.name.clone()).unwrap_or_default(),
                    None => templates
                        .get(i)
                        .map(|n| title_of_stem(n))
                        .unwrap_or_default(),
                }
            } else {
                String::new()
            };
            let tag = format!("btChoose_ChooseChar{i}");
            self.button(
                w,
                &tag,
                rect,
                &skins,
                caption,
                FreeGameAction::PickHero(i),
                true,
            );
        }
        // The picked hero's name and its last stats under the grid (`lbMaincharInfo`'s rule).
        let entries_rows = entries.div_ceil(per_row).max(1);
        let name_base = top + entries_rows as i32 * (bh as i32 + gap_i) + 24;
        let (picked_name, picked_detail) = match (picked_template, picked_imported) {
            (Some(i), _) => self
                .template_info
                .get(i)
                .map_or((String::new(), String::new()), |h| {
                    (h.name.clone(), h.detail.clone())
                }),
            (None, Some(j)) => imported.get(j).map_or((String::new(), String::new()), |h| {
                (h.name.clone(), h.detail.clone())
            }),
            (None, None) => self
                .hero
                .as_ref()
                .map_or((String::new(), String::new()), |h| {
                    (h.name.clone(), h.detail.clone())
                }),
        };
        Self::label(
            w,
            "lbName_ChooseChar",
            0,
            name_base,
            CANVAS_WIDTH,
            picked_name,
            Align::Centre,
            WHITE,
        );
        if !picked_detail.is_empty() {
            // The hero's last stats, centred under its name (one label per line: the character
            // save's line is two - level/experience, then the seven attributes).
            for (i, line) in picked_detail.lines().enumerate() {
                Self::label(
                    w,
                    &format!("lbStats_ChooseChar{i}"),
                    0,
                    name_base + 22 + 20 * i as i32,
                    CANVAS_WIDTH,
                    line,
                    Align::Centre,
                    WHITE,
                );
            }
        }
        // Create (`0x1975`, the pre-load screen's "New Character"): the creation screen, whose
        // hero comes back as the stage's (a small button beside Back).
        let gold = Arc::clone(&self.art.gold);
        self.button(
            w,
            "btCreate_ChooseChar",
            Rect::new(112, 674, 154, 32),
            &gold,
            self.texts.new_character.clone(),
            FreeGameAction::CreateHero,
            true,
        );
        // Back to the stage (the page's own nav; the menu's Back is not this page's).
        let back = Arc::clone(&self.art.back);
        self.button(
            w,
            "btBack_ChooseChar",
            Rect::new(41, 674, 57, 50),
            &back,
            "",
            FreeGameAction::ChooseHero,
            true,
        );
    }
}

/// The engine race of a marker label's text id (1048..=1056): 1 human, 2 dwarf, 3 elf, 4 troll,
/// 5 orc, 6 dark elf; the three numbered "Humans n" labels of the single-hero maps are human.
pub fn race_of_label(text_id: u16) -> Option<u8> {
    match text_id {
        1048 | 1054..=1056 => Some(1),
        1049 => Some(2),
        1050 => Some(3),
        1051 => Some(5),
        1052 => Some(4),
        1053 => Some(6),
        _ => None,
    }
}

/// The list text of a map file stem (`Coop_17_light` -> `Coop 17 light`).
pub fn title_of_stem(stem: &str) -> String {
    stem.replace('_', " ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_name_the_engine_races() {
        assert_eq!(race_of_label(1048), Some(1));
        assert_eq!(race_of_label(1049), Some(2));
        assert_eq!(race_of_label(1050), Some(3));
        assert_eq!(race_of_label(1051), Some(5));
        assert_eq!(race_of_label(1052), Some(4));
        assert_eq!(race_of_label(1053), Some(6));
        assert_eq!(race_of_label(1055), Some(1));
        assert_eq!(race_of_label(7), None);
    }

    #[test]
    fn titles_drop_the_underscores() {
        assert_eq!(title_of_stem("Coop_17_light"), "Coop 17 light");
    }
}

#[cfg(test)]
mod tree_proof {
    #![allow(clippy::panic, clippy::expect_used, clippy::unwrap_used)]
    //! UI-TREE-15 acceptance: the tree the screen keeps equals the flat screen of its state
    //! (`legacy_screen`) in pixels (whole at both sizes in every page and state; after each partial
    //! repaint of a pointer, typing and lobby run at 4K) and in what every pixel hits. Needs the
    //! install and the corpus; skips without them. The maps are synthetic (the proof is about the
    //! screen, not the install's map files).
    use super::*;
    use crate::tree::equiv::{assert_same_hits, median_ms, setup, SIZES};
    use crate::tree::verify::compare;
    use sf_render::hud::Surface;

    fn fonts(loader: &mut AssetLoader, height: u32) -> FontSet {
        FontSet::load(loader, height, &[6, 7]).expect("fonts")
    }

    fn maps() -> Vec<MapEntry> {
        let rgba: Vec<u8> = (0..128 * 128)
            .flat_map(|i: u32| [(i % 251) as u8, (i / 128 % 199) as u8, 90, 255])
            .collect();
        let preview = Texture::from_rgba(128, 128, rgba).map(Arc::new);
        (0..34)
            .map(|i| {
                let stem = format!("Test_Map_{i:02}");
                MapEntry {
                    title: title_of_stem(&stem),
                    stem,
                    side: 256,
                    faction: if i % 2 == 0 {
                        "Light Side"
                    } else {
                        "Dark Side"
                    }
                    .to_string(),
                    level_range: format!("{} - {}", 2 + i % 5, 6 + i % 7),
                    seats: (0..2 + i % 3)
                        .map(|s| SeatInfo {
                            label: format!("Humans {}", s + 1),
                            race: 1,
                            cell: (10 + s as u16, 20),
                            one_race: true,
                        })
                        .collect(),
                    preview: preview.clone(),
                    coop: i % 4 == 0,
                }
            })
            .collect()
    }

    fn panel(loader: &mut AssetLoader, strings: &UiStrings, addon2: bool) -> FreeGamePanel {
        let addons = crate::AddOns {
            addon1: true,
            addon2,
        };
        let mut panel = FreeGamePanel::new(
            loader,
            strings,
            addons,
            maps(),
            (1..=10).map(|n| format!("PDM_{n:02}")).collect(),
        )
        .expect("free-game panel");
        panel.set_hero(Some(HeroInfo::new("Mic", "Level 3")));
        panel.set_template_info(
            (1..=10)
                .map(|n| HeroInfo::new(format!("Hero {n}"), format!("Level {n}")))
                .collect(),
        );
        panel
    }

    fn lobby(hosting: bool, chat: usize) -> LobbyView {
        LobbyView {
            hosting,
            me: if hosting { 1 } else { 2 },
            names: vec!["Mic".into(), "Ann".into(), String::new()],
            ready: vec![true, !hosting, false],
            teams: vec![1, 2, 0],
            team_limit: 2,
            notice: Some("join code: AB12-CD34, the router opened the port by UPnP".into()),
            chat: (0..chat)
                .map(|i| format!("Ann: line {i} of the chat"))
                .collect(),
            waiting: Some("waiting for Ann".into()),
            map_stem: Some("Test_Map_01".into()),
            kinds: vec![0, 0, 1],
            code: hosting.then(|| "AB12-CD34".to_string()),
            ready_me: false,
        }
    }

    fn found() -> Vec<FoundGame> {
        (0..3)
            .map(|i| FoundGame {
                name: format!("Game {i}"),
                map_stem: format!("Test_Map_0{i}"),
                seats_used: 1,
                seats_total: 3,
                password: i == 1,
                difficulty: u8::try_from(i).unwrap_or(1),
                ping_ms: 4 + 4 * u32::try_from(i).unwrap_or(1),
                compatible: i != 2,
                addr: format!("192.168.0.{}:7777", 10 + i),
            })
            .collect()
    }

    /// Every page and state the screen has, built from the public API.
    fn states(loader: &mut AssetLoader, strings: &UiStrings) -> Vec<(String, FreeGamePanel)> {
        let mut out = Vec::new();
        out.push(("setup".to_string(), panel(loader, strings, true)));
        out.push((
            "setup without add-on 2".to_string(),
            panel(loader, strings, false),
        ));
        let mut p = panel(loader, strings, true);
        p.select_map(25);
        out.push(("setup, a scrolled list, map 25".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.act(FreeGameAction::Box(Combo::Difficulty));
        out.push(("setup, difficulty list open".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.act(FreeGameAction::Box(Combo::Network));
        p.act(FreeGameAction::Pick(Combo::Network, 1));
        p.set_found(found());
        p.set_net_notice(Some(
            "3 game(s) found: click one, then Join. The firewall may ask once.".into(),
        ));
        p.set_field(Field::Address, "192.168.0.11:7777");
        p.set_field(Field::Password, "secret");
        p.act(FreeGameAction::Focus(Field::Password));
        out.push(("setup, LAN with found games and fields".to_string(), p));
        // The LAN browser (`cntLANClient`, UI-01-292): the six columns, a picked password game
        // of another version and the plain words about the original's internet service.
        let mut p = panel(loader, strings, true);
        p.act(FreeGameAction::Pick(Combo::Network, 1));
        p.set_found(found());
        p.set_net_notice(Some("3 game(s) found on UDP 25433".into()));
        p.set_field(Field::Password, "secret");
        p.act(FreeGameAction::Browse);
        p.act(FreeGameAction::PickGame(0));
        out.push(("browser, LAN games found".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.act(FreeGameAction::Accept);
        out.push(("stage".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.select_map(8);
        p.act(FreeGameAction::Accept);
        p.toggle_slot(1);
        p.act(FreeGameAction::Box(Combo::Seat(1)));
        out.push(("stage, four seats, a seat list open".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.select_map(1);
        p.act(FreeGameAction::Accept);
        p.set_lobby(lobby(true, 7));
        p.set_slots(vec![
            SlotKind::Human,
            SlotKind::Remote { player: 2 },
            SlotKind::Computer,
        ]);
        p.set_field(Field::Chat, "hello");
        p.act(FreeGameAction::Focus(Field::Chat));
        out.push(("stage, host lobby with chat".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.select_map(1);
        p.act(FreeGameAction::Accept);
        p.set_lobby(lobby(false, 2));
        p.set_slots(vec![
            SlotKind::Remote { player: 1 },
            SlotKind::Human,
            SlotKind::Computer,
        ]);
        out.push(("stage, joiner lobby".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.act(FreeGameAction::Accept);
        p.act(FreeGameAction::ChooseHero);
        p.act(FreeGameAction::PickHero(3));
        p.act(FreeGameAction::ChooseHero);
        out.push(("hero choice".to_string(), p));
        // The imported characters beside the predefined heroes (NET-04): the page lists both,
        // and a pick is the stage's imported hero with its stats line.
        let imported = || {
            vec![HeroInfo {
                name: "Grargan".to_string(),
                detail: "Level 43 · 1404262 XP\nStr 36 · Sta 34 · Dex 32 · Agi 30".to_string(),
                save: Some("save/CHAR/Grargan~Coop_02_light.sav".to_string()),
            }]
        };
        let mut p = panel(loader, strings, true);
        p.set_imported(imported());
        p.open_hero_choice();
        out.push(("hero choice, imported avatars".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.set_imported(imported());
        p.act(FreeGameAction::Accept);
        p.act(FreeGameAction::PickHero(10));
        out.push(("stage, imported hero".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.open_hero_choice();
        out.push(("hero choice first".to_string(), p));
        out
    }

    fn surface_of(frame: &Frame) -> Surface {
        Surface::from_frame(frame.clone())
            .map_err(|_| "no surface")
            .expect("surface")
    }

    fn legacy_picture(screen: &Screen<FreeGameAction>, fonts: &FontSet, w: u32, h: u32) -> Surface {
        crate::render_filling(screen, fonts, w, h)
            .expect("legacy")
            .0
    }

    #[test]
    fn the_tree_draws_the_legacy_pixels_in_every_page_and_state() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for (what, mut p) in states(&mut loader, &strings) {
            for (w, h) in SIZES {
                let fonts = fonts(&mut loader, h);
                let view = Viewport::new(w, h);
                p.kept.invalidate();
                let got = p.picture(&fonts, view).expect("image");
                let legacy = p.legacy_screen();
                let diff = compare(&surface_of(&got), &legacy_picture(&legacy, &fonts, w, h))
                    .expect("size");
                eprintln!(
                    "free game {what} at {w}x{h}: {} differing pixels",
                    diff.differing
                );
                assert_eq!(diff.differing, 0, "{what} at {w}x{h}: {diff:?}");
            }
        }
    }

    #[test]
    fn every_pixel_hits_the_same_control_with_the_same_action() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for (what, mut p) in states(&mut loader, &strings) {
            let legacy = p.legacy_screen();
            assert_same_hits(&format!("free game {what}"), p.tree(), &legacy);
        }
    }

    /// UI-01-292: the LAN browser's grid has the engine's six columns, the map's difficulty and
    /// the ping; a first click picks a row and fills the address, a second joins it, a game of
    /// another protocol version is marked and not joined, and the page keeps the plain words
    /// about the original's internet service.
    #[test]
    fn the_browser_lists_the_engine_columns_and_a_second_click_joins() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.act(FreeGameAction::Pick(Combo::Network, 1));
        p.set_found(found());
        p.act(FreeGameAction::Browse);
        assert!(p.browsing(), "the browse button opens the client page");
        let text = |p: &FreeGamePanel, name: &str| {
            p.tree()
                .find(name)
                .and_then(|node| node.text())
                .unwrap_or("")
                .to_string()
        };
        for (i, head) in p.texts.browse_heads.iter().enumerate() {
            assert_eq!(&text(&p, &format!("lbBrowserHead{i}")), head);
        }
        // Row 0: name, map with its difficulty text, players, ping, status, no lock.
        assert_eq!(text(&p, "lbBrowser0_0"), "Game 0");
        assert_eq!(
            text(&p, "lbBrowser1_0"),
            format!("Test_Map_00 - {}", p.texts.levels[0])
        );
        assert_eq!(text(&p, "lbBrowser2_0"), "1/3");
        assert_eq!(text(&p, "lbBrowser3_0"), "4 ms");
        assert_eq!(text(&p, "lbBrowser4_0"), p.texts.status[0]);
        assert_eq!(text(&p, "lbBrowser5_0"), "");
        // Row 1 has a password: the lock glyph's cell is not empty.
        assert_eq!(text(&p, "lbBrowser5_1"), p.texts.lock);
        // Row 2 speaks another version: marked, not joined.
        assert_eq!(text(&p, "lbBrowser4_2"), p.texts.status[1]);
        // A click picks the row and fills the address; a second click joins it.
        assert_eq!(p.act(FreeGameAction::PickGame(0)), None);
        assert_eq!(p.picked(), Some(0));
        assert_eq!(p.field(Field::Address), "192.168.0.10:7777");
        assert_eq!(
            p.act(FreeGameAction::PickGame(0)),
            Some(FreeGameEvent::Join {
                target: "192.168.0.10:7777".to_string(),
                password: String::new(),
            })
        );
        // The other-version row only says why it cannot be joined.
        p.act(FreeGameAction::PickGame(2));
        assert_eq!(
            p.act(FreeGameAction::PickGame(2)),
            None,
            "a game of another version is not joined"
        );
        assert_eq!(p.field(Field::Address), "192.168.0.12:7777");
        assert!(p.net_notice().is_some(), "the page says why");
        // The plain words are on the page, and Browse goes back to the setup page.
        assert!(p.tree().find("lbBrowserNote0").is_some());
        p.act(FreeGameAction::Browse);
        assert!(!p.browsing());
    }

    /// NET-04: the imported characters are chosen beside the predefined heroes - the same page,
    /// the same pick - and the hero-choice page's Create button raises the creation screen's
    /// event. The picked imported hero is the stage's, and the setup asks for no template (its
    /// character save is the import).
    #[test]
    fn an_imported_avatar_is_picked_beside_the_predefined_and_create_opens_the_creator() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.set_imported(vec![HeroInfo {
            name: "Grargan".to_string(),
            detail: "Level 43 · 1404262 XP\nStr 36 · Sta 34".to_string(),
            save: Some("save/CHAR/Grargan~Coop_02_light.sav".to_string()),
        }]);
        p.act(FreeGameAction::Accept);
        // Both kinds are on the page: the ten templates, then the imported character.
        let picks = |p: &FreeGamePanel| -> Vec<usize> {
            p.tree()
                .buttons()
                .filter_map(|b| match b.action() {
                    Some(FreeGameAction::PickHero(n)) => Some(*n),
                    _ => None,
                })
                .collect()
        };
        p.act(FreeGameAction::ChooseHero);
        assert_eq!(picks(&p), (0..11).collect::<Vec<_>>());
        // The imported one (index 10, after the templates) is the stage's hero.
        p.act(FreeGameAction::PickHero(10));
        assert!(!p.is_hero_choice(), "the pick returns to the stage");
        assert_eq!(p.template(), None);
        assert_eq!(
            p.imported().map(|h| h.name.as_str()),
            Some("Grargan"),
            "the imported hero is picked"
        );
        assert_eq!(
            p.setup().map(|s| s.template),
            Some(String::new()),
            "no template: the character save is the import"
        );
        // Picking a predefined hero replaces it again.
        p.act(FreeGameAction::ChooseHero);
        p.act(FreeGameAction::PickHero(3));
        assert!(p.imported().is_none());
        assert_eq!(p.template(), Some("PDM_04"), "the templates' own order");
        // The page's Create button asks for the creation screen.
        p.act(FreeGameAction::ChooseHero);
        assert_eq!(
            p.act(FreeGameAction::CreateHero),
            Some(FreeGameEvent::CreateHero)
        );
        // Cycling the stage's avatar reaches the imported one and passes it.
        p.act(FreeGameAction::CreateHero); // (no state change: the event only)
        p.act(FreeGameAction::ChooseHero);
        p.act(FreeGameAction::PickHero(0));
        for _ in 0..10 {
            p.act(FreeGameAction::Template);
        }
        assert_eq!(p.imported().map(|h| h.name.as_str()), Some("Grargan"));
        p.act(FreeGameAction::Template);
        assert!(p.imported().is_none() && p.template().is_none());
        // The picked imported hero's stats stand under the grid, inside the page and above the
        // nav row (the level line and the attributes line), drawn from the hero's own numbers.
        p.act(FreeGameAction::ChooseHero);
        p.act(FreeGameAction::PickHero(10));
        p.act(FreeGameAction::ChooseHero);
        let expected = ["Level 43 · 1404262 XP", "Str 36 · Sta 34"];
        let mut drawn = 0usize;
        for id in p.tree().order() {
            let Some(node) = p.tree().node(*id) else {
                continue;
            };
            let Some(text) = node.text().map(str::trim) else {
                continue;
            };
            if !expected.contains(&text) {
                continue;
            }
            drawn += 1;
            let r = node.canvas_rect();
            assert!(
                r.x >= 0
                    && r.w == CANVAS_WIDTH
                    && r.x + r.w as i32 <= CANVAS_WIDTH as i32
                    && r.y >= 0,
                "{text}: {r:?}"
            );
            assert!(
                r.y + r.h as i32 <= 674,
                "{text}: the stats line ends above the nav row ({r:?})"
            );
        }
        assert_eq!(
            drawn,
            expected.len(),
            "the imported hero's stats lines are drawn"
        );
    }

    /// The centre of the enabled button that fires `action`.
    fn at(p: &FreeGamePanel, action: FreeGameAction) -> (i32, i32) {
        let node = p
            .tree()
            .buttons()
            .find(|b| b.action() == Some(&action) && b.is_enabled())
            .unwrap_or_else(|| panic!("no enabled button for {action:?}"));
        let r = node.canvas_rect();
        (r.x + r.w as i32 / 2, r.y + r.h as i32 / 2)
    }

    enum Ev {
        Hover(FreeGameAction),
        Click(FreeGameAction),
        Away,
        Type(char),
        Back,
        Lobby(LobbyView),
        Slots(Vec<SlotKind>),
        Found(Vec<FoundGame>),
        Notice(&'static str),
        Wheel(i32),
        Key(bool),
    }

    #[test]
    fn a_pointer_typing_and_lobby_run_repaints_in_parts_and_equals_a_whole_draw() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let mut p = panel(&mut loader, &strings, true);
        let _ = p.picture(&fonts, view).expect("first");
        let mut legacy = p.legacy_screen();
        use FreeGameAction as A;
        let script = vec![
            Ev::Hover(A::SelectMap(3)),
            Ev::Hover(A::Accept),
            Ev::Click(A::SelectMap(3)),
            Ev::Click(A::SelectMap(5)),
            Ev::Hover(A::Box(Combo::Difficulty)),
            Ev::Click(A::Box(Combo::Difficulty)),
            Ev::Hover(A::Pick(Combo::Difficulty, 2)),
            Ev::Click(A::Pick(Combo::Difficulty, 3)),
            Ev::Click(A::Box(Combo::Network)),
            Ev::Click(A::Pick(Combo::Network, 1)),
            Ev::Click(A::Focus(Field::Address)),
            Ev::Type('1'),
            Ev::Type('9'),
            Ev::Type('2'),
            Ev::Back,
            Ev::Found(found()),
            Ev::Notice("3 game(s) found: click one, then Join"),
            Ev::Click(A::PickGame(1)),
            Ev::Click(A::Focus(Field::Password)),
            Ev::Type('x'),
            Ev::Wheel(3),
            Ev::Click(A::ScrollDown),
            Ev::Click(A::ScrollUp),
            Ev::Click(A::Box(Combo::Avatar)),
            Ev::Away,
            Ev::Click(A::Accept),
            Ev::Hover(A::Start),
            Ev::Click(A::Box(Combo::Startpoint)),
            Ev::Click(A::Pick(Combo::Startpoint, 1)),
            Ev::Click(A::Box(Combo::Seat(0))),
            Ev::Click(A::Pick(Combo::Seat(0), 0)),
            Ev::Lobby(lobby(true, 2)),
            Ev::Slots(vec![
                SlotKind::Remote { player: 1 },
                SlotKind::Human,
                SlotKind::Computer,
                SlotKind::Closed,
            ]),
            Ev::Lobby(lobby(true, 3)),
            Ev::Click(A::Focus(Field::Chat)),
            Ev::Type('h'),
            Ev::Type('i'),
            Ev::Key(true),
            Ev::Lobby(lobby(true, 8)),
            Ev::Click(A::CopyCode),
            Ev::Hover(A::Cancel),
            Ev::Click(A::Cancel),
            Ev::Key(false),
        ];
        let mut partial = 0usize;
        let mut step = 0usize;
        let mut check = |p: &mut FreeGamePanel, legacy: &Screen<FreeGameAction>, what: &str| {
            let got = p.picture(&fonts, view).expect("image");
            let kind = p.last_painted();
            if matches!(kind, Some(Painted::Partial(_) | Painted::Reused)) {
                partial += 1;
            }
            let diff =
                compare(&surface_of(&got), &legacy_picture(legacy, &fonts, w, h)).expect("size");
            eprintln!(
                "free game step {step} ({what}): {kind:?} -> {} differing pixels",
                diff.differing
            );
            assert_eq!(diff.differing, 0, "step {step} ({what}): {diff:?}");
            step += 1;
        };
        for ev in script {
            match ev {
                Ev::Hover(a) => {
                    let (x, y) = at(&p, a);
                    p.pointer_move(x, y);
                    legacy.pointer_move(x, y);
                    check(&mut p, &legacy, "hover");
                }
                Ev::Click(a) => {
                    let (x, y) = at(&p, a);
                    p.pointer_move(x, y);
                    legacy.pointer_move(x, y);
                    check(&mut p, &legacy, "move");
                    p.pointer_down(x, y);
                    legacy.pointer_down(x, y);
                    check(&mut p, &legacy, "down");
                    let _ = p.pointer_up(x, y);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, &format!("up {a:?}"));
                }
                Ev::Away => {
                    let _ = p.act(FreeGameAction::CloseLists);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "close lists");
                }
                Ev::Type(c) => {
                    p.text(c);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "type");
                }
                Ev::Back => {
                    p.backspace();
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "backspace");
                }
                Ev::Lobby(view) => {
                    p.set_lobby(view);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "lobby view");
                }
                Ev::Slots(slots) => {
                    p.set_slots(slots);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "slots");
                }
                Ev::Found(games) => {
                    p.set_found(games);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "found games");
                }
                Ev::Notice(text) => {
                    p.set_net_notice(Some(text.to_string()));
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "notice");
                }
                Ev::Wheel(rows) => {
                    p.wheel(rows);
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "wheel");
                }
                Ev::Key(enter) => {
                    let _ = if enter { p.enter() } else { p.escape() };
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "key");
                }
            }
        }
        assert!(
            partial >= 40,
            "the run repaints in parts ({partial} of {step})"
        );
    }

    /// `cargo test -p sf-ui --release --lib freegame::tree_proof::bench -- --ignored --nocapture`
    #[test]
    #[ignore = "benchmark: run in release with --ignored --nocapture"]
    fn bench_hover_pick_combo_and_lobby_at_4k() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let (w, h) = SIZES[1];
        let fonts = fonts(&mut loader, h);
        let view = Viewport::new(w, h);
        let mut p = panel(&mut loader, &strings, true);
        let _ = p.picture(&fonts, view).expect("first");
        let runs = 9;
        let spot = at(&p, FreeGameAction::Accept);
        let mut flip = false;
        let before_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { spot } else { (700, 700) };
            p.pointer = (x, y);
            let s = p.legacy_screen();
            let _ = legacy_picture(&s, &fonts, w, h);
        });
        let after_hover = median_ms(runs, || {
            flip = !flip;
            let (x, y) = if flip { spot } else { (700, 700) };
            p.pointer_move(x, y);
            let _ = p.picture(&fonts, view).expect("image");
        });
        let mut pick = 0usize;
        let before_pick = median_ms(runs, || {
            pick = (pick + 1) % 6;
            p.select_map(pick);
            let s = p.legacy_screen();
            let _ = legacy_picture(&s, &fonts, w, h);
        });
        let after_pick = median_ms(runs, || {
            pick = (pick + 1) % 6;
            p.select_map(pick);
            let _ = p.picture(&fonts, view).expect("image");
        });
        let mut open = false;
        let before_combo = median_ms(runs, || {
            open = !open;
            p.act(FreeGameAction::Box(Combo::Difficulty));
            let s = p.legacy_screen();
            let _ = legacy_picture(&s, &fonts, w, h);
        });
        let after_combo = median_ms(runs, || {
            open = !open;
            p.act(FreeGameAction::Box(Combo::Difficulty));
            let _ = p.picture(&fonts, view).expect("image");
        });
        p.act(FreeGameAction::CloseLists);
        p.act(FreeGameAction::Accept);
        p.set_lobby(lobby(true, 2));
        let _ = p.picture(&fonts, view).expect("stage");
        let mut chat = 2usize;
        let before_chat = median_ms(runs, || {
            chat = 2 + (chat + 1) % 5;
            p.set_lobby(lobby(true, chat));
            let s = p.legacy_screen();
            let _ = legacy_picture(&s, &fonts, w, h);
        });
        let after_chat = median_ms(runs, || {
            chat = 2 + (chat + 1) % 5;
            p.set_lobby(lobby(true, chat));
            let _ = p.picture(&fonts, view).expect("image");
        });
        eprintln!("== free game at {w}x{h}, median of {runs} (ms) ==");
        eprintln!("hover on/off Accept:  before {before_hover:8.3} | after {after_hover:8.3}");
        eprintln!("map pick:             before {before_pick:8.3} | after {after_pick:8.3}");
        eprintln!("difficulty list:      before {before_combo:8.3} | after {after_combo:8.3}");
        eprintln!("lobby chat line:      before {before_chat:8.3} | after {after_chat:8.3}");
    }
}
