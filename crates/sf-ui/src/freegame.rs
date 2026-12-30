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
use crate::charcreate::{trio, BUTTON_FONT, GOLD, HINT_RECT, LABEL_FONT};
use crate::combo::{ComboArt, ComboBox, ENTRY_H};
use crate::hintbar::Hints;
use crate::netbox::{self, NetBox, Tone};
use crate::own_text::tr;
use crate::scrollbar::{self, ScrollBarArt, ScrollBarParts, ScrollHit};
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
/// The setup page's left column (OURS, owner 2026-12-02, UI-01-327): the current
/// avatar (its 3-D figure, name and level) with the Change avatar button, the enemies'
/// difficulty, the network type and, under it and only for an online type, that type's buttons
/// stacked. The boxes' header labels sit 4 px above them, as the engine's do.
const SETUP_AVATAR: (i32, i32, u32, u32) = (80, 206, 175, 112);
const SETUP_HERO_LINES: (i32, i32) = (94, 334);
const CHANGE_AVATAR_AT: (i32, i32) = (88, 362);
const DIFFICULTY_BOX_Y: i32 = 416;
const ONLINE_TOP: i32 = 515;
const ONLINE_PITCH: i32 = 36;
/// A computer seat's own difficulty drop-down in the player column (OURS).
const LEVEL_BOX: (i32, u32) = (170, 175);
/// Where a seat's controller drop-down sits in the player grid (OURS): its right edge at the
/// status column's (862 + 76).
const SEAT_BOX_X: i32 = 789;
/// A lobby seat's team drop-down (the engine's `cbTeamColor` column, x 425; OURS: sized to
/// "Team 4" and its arrow, ending before the race column at 501).
const TEAM_BOX: (i32, u32) = (420, 79);
/// The Race column's box (ours, FACTION-02-4): in the engine's Ping column (x 349, 76 wide),
/// which the free game leaves empty.
const RACE_BOX: (i32, u32) = (325, 94);
/// The difficulty box's width while the Race column shows: it ends before [`RACE_BOX`].
const LEVEL_BOX_RACES: u32 = 151;
/// The longest race name the closed Race box holds before its arrow (German "Dunkelelfen").
const RACE_CHARS: usize = 11;
/// The network row's box (OURS).
const NETWORK_BOX_Y: i32 = 474;
/// The host page's limits boxes (OURS' place for the engine's `cbPlayerLimit_LANHost` and
/// `cbTeamLimit_LANHost`, 0x19C1 / 0x19C2; LAN and Internet only): the lower free strip of the
/// host page, under the online buttons and the map list, their headers 4 px above.
const LIMIT_BOX_Y: i32 = 636;
/// The lobby stage's team-limit box for the host (MAP-01-15): the joiner's Ready button place.
const STAGE_TEAM_LIMIT: (i32, i32, u32) = (213, 632, 154);
/// The lobby's chat in its own column between the hero's figure and the network box (OURS):
/// the header's baseline, the lines' first baseline and how many show, the field's place and
/// width (the name-field picture stretched to it).
const CHAT_HEADER: i32 = 464;
const CHAT_LINES: (i32, usize) = (484, 3);
const CHAT_FIELD: (i32, i32) = (266, 540);
const CHAT_FIELD_W: u32 = 196;
/// About how many characters fit a 190 px chat line (the label font's average advance is near
/// 7 px; long lines are wrapped at spaces).
const CHAT_CHARS: usize = 25;
/// The lower frame's width in a lobby: stretched from the chat window's own so that the network
/// box lies inside it (OURS).
const LOBBY_FRAME_W: u32 = 897;
/// The lobby's network box (OURS, MP-01-33, `crate::netbox`): in the lower frame, right
/// of the chat, where the single game shows its summary and the map picture. The box's left edge
/// and width, the join code's two baselines and width (beside the Copy button), the rows' first
/// baseline under the code and without one, and their pitch.
const NET_BOX: (i32, u32) = (470, 465);
const NET_CODE: (i32, i32, u32) = (392, 409, 310);
const NET_ROWS_TOP: i32 = 432;
const NET_ROWS_TOP_NO_CODE: i32 = 392;
const NET_PITCH: i32 = 17;
const NET_COPY: (i32, i32) = (778, 378);
/// The Details and More buttons, in the stage's button bar.
/// The rows of the setup page's network line under the map preview.
const SETUP_NOTICE_ROWS: usize = 8;
const NET_DETAILS_X: i32 = 696;
const NET_MORE_X: i32 = 52;
/// The colours of a refusal and of the manual forward in the box.
const WARNING: [u8; 3] = [255, 170, 90];
const ADVICE: [u8; 3] = [250, 230, 120];

/// The LAN browser page (`cntLANClient`, UI-01-292): the client frame
/// `ui_bgr_multiplayer_client_border` (902 x 547) at the host page's setting (50, 162).
const BROWSER_FRAME: (i32, i32) = (50, 162);
/// The six column heads over the grid as (x, width), 26 high at y = 180 (0x00981070): the first
/// two on `ui_btn_column_01`, the others on `ui_btn_column_02`. Their click handler is an empty
/// function (0x00995BA0), so they sort nothing.
const BROWSER_HEADS: [(i32, u32); 6] = [
    (58, 287),
    (345, 287),
    (632, 76),
    (708, 76),
    (784, 76),
    (860, 76),
];
const BROWSER_HEAD_Y: i32 = 180;
/// The grid's cells (0x00981070, 0x0099B380) as (x, width, alignment); its right edge is the lock
/// column's.
const BROWSER_CELLS: [(i32, u32, Align); 6] = [
    (65, 280, Align::Left),
    (345, 287, Align::Left),
    (632, 76, Align::Centre),
    (708, 76, Align::Right),
    (784, 38, Align::Centre),
    (822, 38, Align::Centre),
];
const BROWSER_RIGHT: i32 = 860;
/// The first row's top.
const BROWSER_TOP: i32 = 217;
/// The rows of a page: as many as fit above our note, fewer while the network line under them
/// speaks. Ours: the engine's grid is 387 high and has neither line; its row height is unread.
const BROWSER_ROWS: usize = 17;
const BROWSER_ROWS_NOTICE: usize = 14;
/// The picked row's ground, over the whole width (0x0099B380).
const BROWSER_PICKED: [u8; 4] = [0x09, 0x32, 0x88, 255];
/// The Status mark: one glyph of the grid's face in two palette colours, red (8) for a host that
/// cannot be joined and green (0x19) for one that can (0x0099B380, 0x009909B0).
const STATUS_GLYPH: &str = "\u{8B}";
const STATUS_BAD: [u8; 3] = [0xFF, 0x33, 0x00];
const STATUS_GOOD: [u8; 3] = [0x33, 0xCC, 0x00];
/// The grid's scroll bar (0x00981070), shown when the rows do not fit.
const BROWSER_BAR: (i32, i32, u32) = (925, 230, 352);
/// The plain-words note's first baseline (below the result lines; the buttons are at y = 630).
const BROWSER_NOTE: i32 = 572;

/// Where the stage's frame art `ui_bgr_multiplayer_stage_border` (902 x 292) is drawn.
const STAGE_FRAME_AT: (i32, i32) = (50, 61);
/// The first screen row below the frame art's upper separator line: the art's full-width line
/// is local rows 88..=89 (screen y 149..=150), so the seat grid starts at 151.
const STAGE_SEATS_TOP: i32 = 151;
/// The first screen row of the frame art's lower border: the bright border rows begin at local
/// row 280 (screen y 341; the double line runs local 280..=284, screen 341..=345). The rows
/// must end at or above this boundary. `ui_bgr_multiplayer_chatwindow` sits lower, at (51, 363).
const STAGE_SEATS_BOTTOM: i32 = 341;

/// The pitch of the seat rows of `n`: the single-game r42 layout for up to five seats (31 px),
/// and for 6..=8 seats the free strip between the frame's lines split into `n` nearly equal
/// pitches (nearest integer: 6 -> 32, 7 -> 27, 8 -> 24). Ours: the original's rows are 16-px
/// label rows in scrollable grids (`0x00981070`, `0x00923230`, `0x00922B80`, `0x00AFEE80`);
/// UI-01-328 and PARITY.
fn seat_pitch(n: usize) -> i32 {
    if n <= 5 {
        31
    } else {
        let n = i32::try_from(n).unwrap_or(1).max(1);
        (STAGE_SEATS_BOTTOM - STAGE_SEATS_TOP + n / 2) / n
    }
}

/// The top of seat `i`'s grid row of `n`: up to five seats keep the r42 positions (180 + 31 i);
/// 6..=8 seats start directly below the frame's upper line.
fn seat_top(i: usize, n: usize) -> i32 {
    let i = i32::try_from(i).unwrap_or(0);
    if n <= 5 {
        180 + i * seat_pitch(n)
    } else {
        STAGE_SEATS_TOP + i * seat_pitch(n)
    }
}

/// The height of each seat row's drop-down of `n`: the standard 29-px box up to six seats
/// (and all other pages); for 7 and 8 seats a lower box of no more than the pitch minus one and
/// ending at or above the frame's lower border (26 and 22 px). Ours: UI-01-328.
fn seat_box_h(n: usize) -> u32 {
    if n <= 5 {
        return ENTRY_H;
    }
    let pitch = seat_pitch(n);
    let last_top = STAGE_SEATS_TOP + pitch * (i32::try_from(n).unwrap_or(1).max(1) - 1);
    let room = STAGE_SEATS_BOTTOM - last_top;
    let h = (ENTRY_H as i32).min(pitch - 1).min(room).max(1);
    h as u32
}

/// A seat row's drop-down rectangle at `x`: `width` wide, at the row's top and of the row's
/// height.
fn seat_rect(x: i32, i: usize, n: usize, width: u32) -> Rect {
    Rect::new(x, seat_top(i, n), width, seat_box_h(n))
}

/// The label baseline of seat `i` of `n`: the 16-px label rectangle is centred in the row's box
/// (for the 29-px rows this is the old `top + 20`).
fn seat_base(i: usize, n: usize) -> i32 {
    let h = seat_box_h(n) as i32;
    seat_top(i, n) + (h + 11) / 2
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
/// How far above a label's baseline its 16-px rectangle starts (the widget centres a line in
/// its rectangle; the face's baseline sits 13 px below the rectangle's top).
const BASELINE_UP: i32 = 13;

/// The lobby's fourth level (OURS: the original's difficulty row has three, 0x1BC6..0x1BC8; the
/// owner asked for Easy, Medium, Hard and Extreme, H14). No engine string exists for it.
pub const EXTREME_LABEL: &str = "Extreme";

/// Our own captions of the reworked screens (keys of `own_text`).
pub const CHANGE_AVATAR: &str = "Change avatar";
pub const NOT_BUILT: &str = "{} - not built yet";
/// The stage's Race column (FACTION-02-4, ours: the original has no race per seat).
pub const RACE_HEAD: &str = "Race";
/// The multiplayer controls' words (the engine's LAN screens are DirectPlay's, these controls have
/// no text ids; the captions the table has a row for come from the table).
const NETWORK: &str = "Network";
const SINGLE_GAME: &str = "Single game";
const JOIN_AT: &str = "Join at";
const COMPUTER: &str = "Computer";
const CLOSED: &str = "Closed";
const OPEN_SEAT: &str = "(open)";
const READY: &str = "Ready";
const NOT_READY: &str = "Not ready";
const CHAT: &str = "Chat";
const BROWSE_GAMES: &str = "Browse games";
const HOSTING: &str = "Hosting";
const JOINED: &str = "Joined";
const TEAMS: &str = "Teams";
/// The lobby's waiting line (`sf_net::lobby::Host::waiting` writes it in English).
pub const WAIT_SEAT: &str = "waiting for a player to take the open seat";
pub const WAIT_FOR: &str = "waiting for {}";
/// Stamina's short name in a hero's stats line. The other six are table rows (0x11B6,
/// 0x11B8..0x11BC); stamina's own, 0x11B7, is the row "Off" in every language but German.
pub const STAMINA_SHORT: &str = "Sta";
/// The plain words about the original's internet service (OURS, owner decision: the service is
/// gone and the screen says so). Two lines of the browser page.
const BROWSE_NOTE: &str = "The original's internet service is gone. This page lists the games on \
                           your local network; a game over the internet joins with the host's join \
                           code typed in the field, not from a list.";
/// The shipped maps' marker tags that are words (chunk `0x35`). They are stored in English only
/// and the original shows them raw in every language; ours translates them (docs/PARITY.md).
/// `RPG`, the level numbers and a mod's own tags stay as they are.
const TAGS: [&str; 3] = ["Dark Side", "Light Side", "Questgiver Map"];
pub const OWN_TEXTS: [&str; 24] = [
    CHANGE_AVATAR,
    NOT_BUILT,
    RACE_HEAD,
    EXTREME_LABEL,
    NETWORK,
    SINGLE_GAME,
    JOIN_AT,
    COMPUTER,
    CLOSED,
    OPEN_SEAT,
    READY,
    NOT_READY,
    CHAT,
    BROWSE_GAMES,
    HOSTING,
    JOINED,
    TEAMS,
    WAIT_SEAT,
    WAIT_FOR,
    BROWSE_NOTE,
    STAMINA_SHORT,
    TAGS[0],
    TAGS[1],
    TAGS[2],
];

/// The characters a line of the map info holds (its box is 230 px wide) and the lines of the box.
const INFO_CHARS: usize = 32;
const INFO_ROWS: usize = 8;
/// The characters a line of the stage's summary holds (260 px).
const SUMMARY_CHARS: usize = 37;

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
    /// The seat's team in a versus map (MAP-01-15, `0x0098F4E0`): 1..=the team limit of its
    /// section, the group of the section the start belongs to (the original's alliance byte + 1:
    /// team 1 is the engine's team 0); 0 for a free game list (no teams).
    pub team: u8,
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
    /// The most players and teams of a versus map (`SeatSections::versus_size`, `0x009D98A0`);
    /// `None` for a map with a free game list or without start points.
    pub versus_size: Option<(usize, usize)>,
    pub seats: Vec<SeatInfo>,
    /// The `0x35` overview, RGBA 128 x 128; `None` for a map without one.
    pub preview: Option<Arc<Texture>>,
    /// Whether this is one of the free game's **coop** maps (see [`is_coop_map`]): the lobby opens
    /// its computer seats closed then (owner decision 11-20, UI-01-66 round 4).
    pub coop: bool,
    /// Whether a start of the map has a race monument of its own (FACTION-02-3). Without one (the
    /// RPG maps) the stage has no Race column (owner 2026-12-22, FACTION-02-4).
    pub race_starts: bool,
    /// A versus map's sections by team limit (MAP-01-15, `0x0098FD20` / `0x0098F4E0`): index 0,
    /// 1, 2 = a game of 2, 3, 4 teams; each is the teams of its section, each team its start
    /// points in seat order (every seat carries its team). An empty entry: the map offers no game
    /// with that team limit; a free game map has none at all.
    pub teams: [Vec<Vec<SeatInfo>>; 3],
}

impl MapEntry {
    /// Whether the map is seated by versus sections (keys 0..2) rather than a free game list.
    pub fn has_sections(&self) -> bool {
        self.teams.iter().any(|section| !section.is_empty())
    }

    /// Whether the map offers a versus section for `team_limit` teams (2..=4).
    pub fn has_section(&self, team_limit: u8) -> bool {
        matches!(team_limit, 2..=4)
            && self
                .teams
                .get(usize::from(team_limit - 2))
                .is_some_and(|section| !section.is_empty())
    }

    /// The map's seats for a lobby with `team_limit` teams (MAP-01-15): a versus map's section
    /// seats, team after team (every start point of the section); a free game map's list (the
    /// map has no sections). `None`: the map has sections but none for that team limit.
    pub fn seats_for(&self, team_limit: u8) -> Option<Vec<SeatInfo>> {
        if !self.has_sections() {
            return Some(self.seats.clone());
        }
        let section = self.teams.get(usize::from(team_limit.checked_sub(2)?))?;
        (!section.is_empty()).then(|| section.iter().flatten().cloned().collect())
    }

    /// The team limit a lobby opens on: the one asked for (2..=4) when the map has a section
    /// for it, else the nearest the map has (a higher one first, then a lower one); a free game
    /// map keeps the asked limit.
    pub fn lobby_team_limit(&self, want: u8) -> u8 {
        let want = want.clamp(2, 4);
        if !self.has_sections() || self.has_section(want) {
            return want;
        }
        (want..=4)
            .find(|t| self.has_section(*t))
            .or_else(|| (2..want).rev().find(|t| self.has_section(*t)))
            .unwrap_or(want)
    }

    /// The team limits (2, 3, 4) the map offers a versus section for, ascending.
    pub fn team_limits(&self) -> Vec<u8> {
        (2..=4).filter(|t| self.has_section(*t)).collect()
    }

    /// The team of a seat of a lobby with `team_limit` teams, 1-based: the seat's own team in
    /// its section; 0 for a free game map (teams chosen freely there, as before).
    pub fn seat_team(&self, team_limit: u8, seat: usize) -> u8 {
        if !self.has_sections() {
            return 0;
        }
        self.seats_for(team_limit)
            .and_then(|seats| seats.get(seat).map(|s| s.team))
            .unwrap_or(0)
    }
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
    /// Each seat's computer difficulty (0 Easy ..= 3 Extreme), in seat order: what a computer
    /// seat plays at (owner 2026-12-02, UI-01-327). A seat nobody set takes
    /// `difficulty`.
    pub levels: Vec<u8>,
    /// Each seat's race, in seat order (FACTION-02-4, ours): the seat's own ([`SeatInfo::race`])
    /// unless the Race column chose another shipped race or a mod race. The seat's monument
    /// is re-kinded to it at load.
    pub races: Vec<u8>,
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
    /// The host's player limit (0 before the lobby named one).
    pub player_limit: u8,
    /// What the network box shows: the addresses, a refusal and what to do about it, the
    /// router's kind (`crate::netbox`).
    pub net: NetBox,
    /// The chat's last lines, oldest first.
    pub chat: Vec<String>,
    /// The `waiting for <name>` line, when a peer still has to arrive or ready up.
    pub waiting: Option<String>,
    /// The map the lobby runs (the joiner shows the host's choice; the host its own).
    pub map_stem: Option<String>,
    /// One row per seat: the lobby's seat kind (0 open for a player, 1 computer, 2 closed).
    pub kinds: Vec<u8>,
    /// One row per seat: the computer difficulty the lobby holds for it (0 ..= 3).
    pub levels: Vec<u8>,
    /// One row per seat: the race the lobby holds for it (0 = the seat's own, FACTION-02-4).
    pub races: Vec<u8>,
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
    /// The name this player announces in a multiplayer lobby (setup and browser pages): the
    /// announced game name and player name. Kept to [`NAME_FIELD_BYTES`], the lobby wire's
    /// player-name bound (`sf_net::lobby::MAX_NAME`, 64 bytes).
    Name,
}

/// The longest player name the lobby wire carries: `sf_net::lobby::MAX_NAME`, 64 bytes (cut on a
/// character boundary). The name field never takes more.
pub const NAME_FIELD_BYTES: usize = 64;

impl Field {
    fn index(self) -> usize {
        match self {
            Field::Address => 0,
            Field::Password => 1,
            Field::Chat => 2,
            Field::Name => 3,
        }
    }

    /// The longest text a field takes (characters; [`Field::Name`] is bounded in bytes by
    /// [`NAME_FIELD_BYTES`] instead).
    fn limit(self) -> usize {
        match self {
            Field::Address => 64,
            Field::Password => 32,
            Field::Chat => 120,
            Field::Name => NAME_FIELD_BYTES,
        }
    }
}

/// `text` cut to `max` bytes on a character boundary.
fn clip_bytes(text: &str, max: usize) -> String {
    let mut out = String::new();
    for c in text.chars() {
        if out.len() + c.len_utf8() > max {
            break;
        }
        out.push(c);
    }
    out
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
    /// The host sets a computer seat's difficulty (0 ..= 3).
    SeatLevel {
        seat: usize,
        level: u8,
    },
    /// The host changes the lobby's player limit (`0x19C1`).
    PlayerLimit(u8),
    /// The host changes the lobby's team limit (`0x19C2`, `0x00994120` case 1): the seats are
    /// rebuilt from the map's section for the new limit (MAP-01-15).
    TeamLimit(u8),
    /// A seat's race in a lobby (FACTION-02-4): the host's for its own and the computer seats, a
    /// joiner's for its own.
    SeatRace {
        seat: usize,
        race: u8,
    },
    /// Seat `seat`'s occupant takes start `to` (FACTION-02-6): each player its own, the host a
    /// computer's too.
    SeatStart {
        seat: usize,
        to: usize,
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
    /// The setup page's Change avatar button: open the creation screen.
    CreateHero,
    /// The lobby page was left (Cancel, Back, Escape): the app closes the lobby.
    LeaveLobby,
}

/// The drop-downs of the screen that can be used.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combo {
    /// `cbDifficulty`: Enemies less / normal / more (and Extreme, ours).
    Difficulty,
    /// `cbStartpoint`: the human's seat.
    Startpoint,
    /// A seat's controller in the player grid (ours): Computer / Closed (in a lobby, the
    /// host's Player / Computer / Closed).
    Seat(usize),
    /// The host page's player limit (`cbPlayerLimit_LANHost`, `0x19C1`): 2..=8 players.
    PlayerLimit,
    /// The host page's team limit (`cbTeamLimit_LANHost`, `0x19C2`): 2..=4 teams.
    TeamLimit,
    /// The network mode (OURS): Single game / LAN / Internet.
    Network,
    /// A seat's team in a lobby (the engine's `cbTeamColor` column): none, Team 1..limit.
    Team(usize),
    /// A computer seat's difficulty (ours, owner 2026-12-02).
    Level(usize),
    /// A seat's race (ours, FACTION-02-4): a shipped race or an enabled mod race.
    Race(usize),
    /// A lobby seat's start location (FACTION-02-6).
    SeatStart(usize),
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
    /// The network box's Details toggle.
    NetDetails,
    /// The More mark of network lines that do not fit: their next page.
    NetMore,
    /// The setup page's Change avatar button: the app opens the creation screen (`0x1975` "New
    /// Character", `UI-01-90`) and the created hero comes back as the screen's hero.
    CreateHero,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Page {
    Setup,
    Stage,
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
    /// A seat's controller (OURS): Computer, Closed.
    seat_kinds: [String; 2],
    /// The lobby's ready mark beside a remote player's name (`0x19A9`, the engine's `cbStatus`).
    ready: String,
    /// The host page's limit captions: player limit `0x19C1` (`cbPlayerLimit_LANHost`) and team
    /// limit `0x19C2` (`cbTeamLimit_LANHost`).
    player_limit: String,
    team_limit: String,
    /// The lobby's team column word (`0x19A6`; the engine draws a colour box).
    team: String,
    startpoint: String,
    start: String,
    cancel: String,
    level: String,
    /// The map info's labels: "Map Name" 0x19C4, "max. number of Players" 0x19C5, "max. number of
    /// teams" 0x19D2, "Race, level area" 0x1BFB (UI-01-66, `0x009D4BA0` / `0x009D5020`).
    map_name: String,
    max_players: String,
    max_teams: String,
    race_level: String,
    password: String,
    player: String,
    /// The other heading captions `0x19A5`, `0x19A6` (Team) and `0x19A8` (r60).
    heads: [String; 3],
    join: String,
    create: String,
    refresh: String,
    main_character: String,
    /// The multiplayer controls' words (OURS: the engine's LAN screens are DirectPlay's, these
    /// controls have no text ids): the network row, its three modes, the join field's label,
    /// the host's seat kinds, Ready / Not ready, the chat field's label.
    network: String,
    net_modes: [String; 3],
    join_at: String,
    /// The lobby name field's label (`0x1B0F` "Name of player").
    name_label: String,
    lobby_kinds: [String; 3],
    ready_button: [String; 2],
    chat: String,
    /// The LAN browser's column headers (UI-01-292): "Game" 0x19A2, "Map" 0x19A3, "Player"
    /// 0x19A4, "Ping" 0x19A5, "Status" 0x1C31.
    browse_heads: [String; 5],
    /// The lock glyph 0x8D of a password game's cell (the engine's grid column 5).
    lock: String,
    /// The setup page's "Browse games" (OURS: the engine's pre-main choice walks these pages).
    browse: String,
    /// The plain words about the original's internet service (OURS, owner decision: the
    /// service is gone and the screen says so).
    browse_note: String,
    /// The controls' tooltips (UI-01-367) and, by template, the ready-made avatars'
    /// descriptions.
    hints: Hints,
    ready_made: Vec<String>,
    /// "A game with this name already exists" (0x1B78): hosting a game whose name is in the
    /// LAN list is refused (0x00994C60 cases 5 and 6).
    name_exists: String,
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
    /// The browser grid's scroll bar.
    bar: ScrollBarArt,
    /// The browser's picked row's ground, a row in size.
    picked: Skin,
    /// Hit areas that draw nothing.
    clear: Arc<ButtonSkins>,
}

/// What a rebuild of the screen keeps of the player's choices ([`FreeGamePanel::choices`]).
#[derive(Clone, Debug)]
pub struct Choices {
    pub net: NetMode,
    stem: Option<String>,
    difficulty: u8,
    fields: [String; 4],
    slots: Vec<SlotKind>,
    races: Vec<Option<u8>>,
    /// The host page's limits (`0x19C1` / `0x19C2`), kept across the hero screen.
    team_limit: u8,
    player_limit: u8,
}

/// `wanted` if that level can be picked, else the nearest built one below it, else above.
pub fn pickable_level(built: &[bool; 4], wanted: u8) -> u8 {
    let wanted = wanted.min(3);
    let is = |level: &u8| built.get(usize::from(*level)).copied().unwrap_or(false);
    (0..=wanted)
        .rev()
        .find(is)
        .or_else(|| (wanted..4).find(is))
        .unwrap_or(wanted)
}

/// The free-game setup screen.
pub struct FreeGamePanel {
    art: Art,
    texts: Texts,
    /// The maps of the current list the host page's limits let through (`0x0099D3E0`).
    maps: Vec<MapEntry>,
    /// Every map of the current list before the limit filter (`set_maps`).
    all_maps: Vec<MapEntry>,
    /// The host page's player limit (`0x19C1`): 2..=8, filters the map list in a network mode
    /// (`0x0099D3E0`); the single game has the fixed limit 1.
    player_limit: u8,
    /// The host page's team limit (`0x19C2`): 2..=4, the section a network lobby opens on and
    /// the filter's count for a versus map.
    team_limit: u8,
    /// The seats of the map on the stage: the map's own list, or in a lobby the section of the
    /// lobby's team limit (MAP-01-15).
    seats: Vec<SeatInfo>,
    templates: Vec<String>,
    /// The name and level of each template (from its `.des`), parallel to `templates`.
    template_info: Vec<HeroInfo>,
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
    fields: [String; 4],
    focus: Option<Field>,
    /// The LAN search's games.
    found: Vec<FoundGame>,
    /// The browser's first shown row, and the scroll bar's drag: where the thumb was taken and the
    /// first row then.
    browse_first: usize,
    browse_drag: Option<(i32, usize)>,
    /// The browser's picked row (the engine's selection; a second click joins it).
    picked: Option<usize>,
    /// A line about the network on the setup page (a search's result, a join's refusal, the
    /// first-run firewall notice).
    net_notice: Option<String>,
    /// The network box shows the details; the first row of the page of network lines shown.
    net_details: bool,
    net_first: usize,
    difficulty: u8,
    /// The drop-down whose list is open.
    open: Option<Combo>,
    /// The computer difficulty the player set per seat (`None`: the page's difficulty).
    levels: Vec<Option<u8>>,
    /// Which levels play differently from a lower one and can be picked for a seat.
    levels_built: [bool; 4],
    /// The races a seat may play, in the list's order (`(race, name)`, FACTION-02-4): the six
    /// shipped ones and every enabled mod race. The Race column shows only while a mod race is
    /// among them.
    race_choices: Vec<(u8, String)>,
    /// The race the player chose per seat (`None`: the seat's own).
    races: Vec<Option<u8>>,
    /// The predefined hero chosen, `None` = the avatar of the step ([`FreeGamePanel::hero`])
    /// or the first ready-made hero when there is none ([`FreeGamePanel::setup`]).
    template: Option<usize>,
    hero: Option<HeroInfo>,
    /// The widget tree and its kept picture (UI-TREE-15): [`FreeGamePanel::rebuild`] builds the
    /// flat widget list from the state and the tree follows it through its setters, so a hover,
    /// a map pick or a chat line repaints only the nodes whose pixels change.
    kept: Kept<FreeGameAction>,
    /// The flat screen the tree last followed (the builder's output; no pointer events reach it).
    flat: Screen<FreeGameAction>,
    pointer: (i32, i32),
    /// `<>HintExtPreMulti`: the tooltip of the control under the pointer, empty for none
    /// (UI-01-367).
    hint: String,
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
            bar: ScrollBarArt::of_height(loader, BROWSER_BAR.2),
            picked: Texture::from_rgba(1, 1, BROWSER_PICKED.to_vec())
                .map(|t| {
                    let width = u32::try_from(BROWSER_RIGHT - BROWSER_CELLS[0].0).unwrap_or(0);
                    Skin::from_texture("browser_picked", Arc::new(t), width, ROW_H as u32)
                })
                .unwrap_or_default(),
            clear: Arc::new(ButtonSkins {
                normal: Skin::default(),
                hover: None,
                pressed: Skin::default(),
                disabled: Skin::default(),
            }),
        };
        let s = |id: u16| strings.get(id);
        let texts = Texts {
            title: s(0x1BC0).to_uppercase(),
            settings: s(0x19C6),
            difficulty: s(0x1BC5),
            levels: [s(0x1BC6), s(0x1BC7), s(0x1BC8), tr(EXTREME_LABEL)],
            seat_kinds: [tr(COMPUTER), tr(CLOSED)],
            ready: s(0x19A9),
            player_limit: s(0x19C1),
            team_limit: s(0x19C2),
            team: s(0x19A6),
            startpoint: s(0x19A7),
            start: s(0x19A0),
            cancel: s(0x19A1),
            level: s(0x1149),
            map_name: s(0x19C4),
            max_players: s(0x19C5),
            max_teams: s(0x19D2),
            race_level: s(0x1BFB),
            password: s(0x19C0),
            player: s(0x19A4),
            heads: [s(0x19A5), s(0x19A6), s(0x19A8)],
            join: s(0x1999),
            create: s(0x199A),
            refresh: s(0x1B10),
            main_character: s(0x1145),
            network: tr(NETWORK),
            net_modes: [tr(SINGLE_GAME), s(0x1997), s(0x1998)],
            join_at: tr(JOIN_AT),
            name_label: s(0x1B0F),
            lobby_kinds: [s(0x19A4), tr(COMPUTER), tr(CLOSED)],
            ready_button: [tr(READY), tr(NOT_READY)],
            chat: tr(CHAT),
            browse_heads: [s(0x19A2), s(0x19A3), s(0x19A4), s(0x19A5), s(0x1C31)],
            lock: "\u{8D}".to_string(),
            browse: tr(BROWSE_GAMES),
            browse_note: tr(BROWSE_NOTE),
            hints: Hints::load(strings, &crate::hintbar::FREE_GAME),
            ready_made: templates
                .iter()
                .map(|stem| crate::hintbar::ready_made(strings, stem))
                .collect(),
            name_exists: s(0x1B78),
        };
        let mut panel = Self {
            art,
            texts,
            maps: Vec::new(),
            all_maps: maps,
            player_limit: 2,
            team_limit: 2,
            seats: Vec::new(),
            templates,
            template_info: Vec::new(),
            page: Page::Setup,
            selected: 0,
            scroll: 0,
            slots: Vec::new(),
            lobby: None,
            net: NetMode::Single,
            fields: Default::default(),
            focus: None,
            found: Vec::new(),
            browse_first: 0,
            browse_drag: None,
            picked: None,
            net_notice: None,
            net_details: false,
            net_first: 0,
            difficulty: 1,
            open: None,
            levels: Vec::new(),
            levels_built: [true; 4],
            race_choices: Vec::new(),
            races: Vec::new(),
            template: None,
            hero: None,
            kept: Kept::new(Tree::new(SCREEN_NAME)),
            flat: Screen::new(SCREEN_NAME),
            pointer: (-1, -1),
            hint: String::new(),
            next_tag: 0,
        };
        panel.maps = panel.visible_maps();
        panel.sync_seats();
        panel.reset_slots();
        panel.rebuild();
        Ok(panel)
    }

    /// The maps of the list the host page's limits let through (`0x0099D3E0`): a map with
    /// versus sections needs the section for the team limit (else it is hidden, as a map the
    /// original lacks a section for) and that section's total start count at least the player
    /// limit; a free game map needs its key-3 list to seat at least the player limit. In the
    /// single game the player limit is 1 and the limit rows are not offered (the original's
    /// single free game reads the key-3 list); our solo versus maps (sections in the single
    /// game, RESTORE-02-33) stay listed. While a lobby is open the list is not shown and every
    /// map stays (the stage follows the lobby's map).
    fn visible_maps(&self) -> Vec<MapEntry> {
        if self.lobby.is_some() {
            return self.all_maps.clone();
        }
        let (player, team) = if self.net == NetMode::Single {
            (1u8, 0u8)
        } else {
            (self.player_limit, self.team_limit)
        };
        self.all_maps
            .iter()
            .filter(|m| {
                if m.has_sections() {
                    if team == 0 {
                        return true;
                    }
                    let count = m.seats_for(team).map_or(0, |s| s.len());
                    count != 0 && count >= usize::from(player)
                } else {
                    let count = m.seats.len();
                    count != 0 && count >= usize::from(player)
                }
            })
            .cloned()
            .collect()
    }

    /// The player limit of the host page (`0x19C1`, 2..=8).
    pub fn player_limit(&self) -> u8 {
        self.player_limit
    }

    /// The team limit of the host page (`0x19C2`, 2..=4).
    pub fn team_limit(&self) -> u8 {
        self.team_limit
    }

    /// The team limits a host may pick for the selected map on the stage: the versus sections
    /// the map has (2, 3, 4); empty for a free game map.
    fn stage_team_limits(&self) -> Vec<u8> {
        self.maps
            .get(self.selected)
            .map(MapEntry::team_limits)
            .unwrap_or_default()
    }

    /// A host-page limit changed: rebuild the visible list (`0x0099D3E0`). The selected map
    /// stays when it is still listed; when the new limits hide it, no map is selected (as the
    /// original leaves the list without a selection) and the stage has no seats until another
    /// map is picked.
    fn limits_changed(&mut self) {
        let prev = self.maps.get(self.selected).map(|m| m.stem.clone());
        self.maps = self.visible_maps();
        self.scroll = 0;
        match prev.and_then(|stem| {
            self.maps
                .iter()
                .position(|m| m.stem.eq_ignore_ascii_case(&stem))
        }) {
            Some(i) => {
                self.selected = i;
                self.sync_seats();
                if self.slots.len() != self.seats.len() {
                    self.reset_slots();
                }
            }
            None => {
                // No row selected: `selected` past the end keeps `maps().get(selected)` None.
                self.selected = self.maps.len();
                self.seats.clear();
                self.slots.clear();
                self.races.clear();
            }
        }
        self.rebuild();
    }

    /// Take the active seats from the selected map: in a lobby its section for the lobby's team
    /// limit, in a network setup the section for the host page's team limit, otherwise the
    /// map's own list.
    fn sync_seats(&mut self) {
        let limit = match (&self.lobby, self.net) {
            (Some(l), _) => Some(l.team_limit),
            (None, NetMode::Single) => None,
            (None, _) => Some(self.team_limit),
        };
        let Some(map) = self.maps.get(self.selected) else {
            self.seats.clear();
            return;
        };
        self.seats = if map.has_sections() {
            limit
                .and_then(|l| map.seats_for(l))
                .unwrap_or_else(|| map.seats.clone())
        } else {
            map.seats.clone()
        };
    }

    /// The seats the stage shows now: the map's own list, or in a lobby the seats of the
    /// section for its team limit.
    pub fn stage_seats(&self) -> &[SeatInfo] {
        &self.seats
    }

    /// The hero of the hero step: shown on the left, and the hero of the game until the
    /// "predefined Avatar" button picks a template.
    pub fn set_hero(&mut self, hero: Option<HeroInfo>) {
        self.hero = hero;
        self.template = None;
        self.rebuild();
    }

    /// Where the 3-D hero is laid over the stage (the lower frame's left): `Some` on the
    /// stage while the hero of the hero step is the chosen one.
    pub fn avatar_rect(&self) -> Option<Rect> {
        if self.template.is_none() && self.hero.is_none() {
            return None;
        }
        // An open list over the setup page's figure would be painted over by it.
        match self.page {
            Page::Stage => Some(Rect::new(64, 372, 190, 204)),
            Page::Setup if self.open.is_none() => Some(Rect::new(
                SETUP_AVATAR.0,
                SETUP_AVATAR.1,
                SETUP_AVATAR.2,
                SETUP_AVATAR.3,
            )),
            _ => None,
        }
    }

    /// The name and level of each predefined template, in the order of the template list (the
    /// stage shows the picked one's lines).
    pub fn set_template_info(&mut self, info: Vec<HeroInfo>) {
        self.template_info = info;
        self.rebuild();
    }

    /// The free game takes the first of the ten ready-made heroes (`templates[0]`): the hero
    /// the dev `--freegame` path and the scenario tests play, and the stand-in when the screen
    /// has no hero of its own (`setup`). The hero-choice page and the stage's avatar cycling
    /// button are gone (UI-01-327); this is the one ready-made pick kept.
    pub fn choose_first_ready_made(&mut self) {
        self.template = (!self.templates.is_empty()).then_some(0);
        self.rebuild();
    }

    /// The chosen ready-made hero's template stem, when one is (picked for the dev `--freegame`
    /// path, the sim tests or the stand-in; the scenario probe reads it).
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
        // The host's limits drive the stage's section rows (MAP-01-15).
        if (2..=4).contains(&view.team_limit) {
            self.team_limit = view.team_limit;
        }
        if (2..=8).contains(&view.player_limit) {
            self.player_limit = view.player_limit;
        }
        self.lobby = Some(view);
        // A lobby's list is not shown: keep every map for the stage's map lookup.
        let stem = self.maps.get(self.selected).map(|m| m.stem.clone());
        self.maps = self.visible_maps();
        if let Some(i) = stem.and_then(|s| {
            self.maps
                .iter()
                .position(|m| m.stem.eq_ignore_ascii_case(&s))
        }) {
            self.selected = i;
        }
        self.sync_seats();
        if self.slots.len() != self.seats.len() {
            self.reset_slots();
        }
        self.rebuild();
    }

    /// Close the lobby view (the session ended or the screen left it).
    pub fn clear_lobby(&mut self) {
        self.lobby = None;
        self.net_details = false;
        self.net_first = 0;
        let stem = self.maps.get(self.selected).map(|m| m.stem.clone());
        self.maps = self.visible_maps();
        self.scroll = 0;
        self.selected = match stem.and_then(|s| {
            self.maps
                .iter()
                .position(|m| m.stem.eq_ignore_ascii_case(&s))
        }) {
            Some(i) => i,
            None if self.maps.is_empty() => 0,
            None => self.maps.len(),
        };
        self.sync_seats();
        if self.slots.len() != self.seats.len() {
            self.reset_slots();
        }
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
        self.all_maps = maps;
        self.maps = self.visible_maps();
        self.selected = 0;
        self.scroll = 0;
        if self.maps.is_empty() {
            self.seats.clear();
            self.slots.clear();
            self.races.clear();
            self.rebuild();
            return;
        }
        match stem.and_then(|stem| {
            self.maps
                .iter()
                .position(|m| m.stem.eq_ignore_ascii_case(&stem))
        }) {
            Some(i) => self.select_map(i),
            None => self.select_map(0),
        }
    }

    /// What the player chose on this screen, to carry over a rebuild (the trip to the creation
    /// screen and back).
    pub fn choices(&self) -> Choices {
        Choices {
            net: self.net,
            stem: self.maps.get(self.selected).map(|m| m.stem.clone()),
            difficulty: self.difficulty,
            fields: self.fields.clone(),
            slots: self.slots.clone(),
            races: self.races.clone(),
            team_limit: self.team_limit,
            player_limit: self.player_limit,
        }
    }

    /// Take up [`FreeGamePanel::choices`] again. The caller sets the network mode's map list
    /// first (its maps differ), then calls this.
    pub fn restore(&mut self, choices: &Choices) {
        self.net = choices.net;
        self.difficulty = choices.difficulty.min(3);
        self.fields = choices.fields.clone();
        self.team_limit = choices.team_limit.clamp(2, 4);
        self.player_limit = choices.player_limit.clamp(2, 8);
        self.maps = self.visible_maps();
        if let Some(stem) = &choices.stem {
            // The seats and their races are the map's: they come back only with the same map.
            let lobby = choices
                .slots
                .iter()
                .any(|s| matches!(s, SlotKind::Remote { .. }));
            if self.select_stem(stem) && !lobby && self.slots.len() == choices.slots.len() {
                self.slots = choices.slots.clone();
                self.races = choices.races.clone();
            }
        }
        self.rebuild();
    }

    /// Which computer difficulties can be picked per seat (the others are greyed, "not built
    /// yet").
    pub fn set_levels_built(&mut self, built: [bool; 4]) {
        self.levels_built = built;
        self.rebuild();
    }

    /// The computer difficulty seat `seat` plays at: the lobby's, else what the player set, else
    /// the page's difficulty - and a level that can be picked.
    pub fn seat_level(&self, seat: usize) -> u8 {
        let wanted = self
            .lobby
            .as_ref()
            .and_then(|l| l.levels.get(seat).copied())
            .or_else(|| self.levels.get(seat).copied().flatten())
            .unwrap_or(self.difficulty)
            .min(3);
        pickable_level(&self.levels_built, wanted)
    }

    /// The races a seat may choose (FACTION-02-4): `(race, name)` in the list's order. The app
    /// hands the six shipped races and the enabled mod races; without a mod race (race > 6) the
    /// stage has no Race column.
    pub fn set_race_choices(&mut self, choices: Vec<(u8, String)>) {
        self.race_choices = choices;
        self.rebuild();
    }

    /// Whether the stage offers the Race column: a faction mod adds a race (always on then,
    /// owner 2026-12-21) and the map's starts have race monuments (owner 2026-12-22: the RPG maps
    /// have none, so the choice would do next to nothing there).
    pub fn races_offered(&self) -> bool {
        self.race_choices.iter().any(|(race, _)| *race > 6)
            && self.maps.get(self.selected).is_some_and(|m| m.race_starts)
    }

    /// The race seat `seat` plays: the lobby's, else the player's choice, else the seat's own.
    pub fn seat_race(&self, seat: usize) -> u8 {
        let own = self.seats.get(seat).map_or(1, |s| s.race);
        if !self.races_offered() {
            return own;
        }
        self.lobby
            .as_ref()
            .and_then(|l| l.races.get(seat).copied())
            .filter(|r| *r != 0)
            .or_else(|| self.races.get(seat).copied().flatten())
            .filter(|r| self.race_choices.iter().any(|(c, _)| c == r))
            .unwrap_or(own)
    }

    /// Choose seat `seat`'s race (a scenario's preset; the Race column's pick). A race the list
    /// does not hold is refused.
    pub fn set_seat_race(&mut self, seat: usize, race: u8) -> bool {
        if !self.races_offered() || !self.race_choices.iter().any(|(r, _)| *r == race) {
            return false;
        }
        if self.races.len() < self.slots.len() {
            self.races.resize(self.slots.len(), None);
        }
        let Some(slot) = self.races.get_mut(seat) else {
            return false;
        };
        *slot = Some(race);
        self.rebuild();
        true
    }

    /// A text field's content.
    pub fn field(&self, field: Field) -> &str {
        self.fields.get(field.index()).map_or("", String::as_str)
    }

    /// Set a text field (a scenario's preset, a paste).
    pub fn set_field(&mut self, field: Field, text: &str) {
        if let Some(slot) = self.fields.get_mut(field.index()) {
            *slot = if field == Field::Name {
                clip_bytes(text, NAME_FIELD_BYTES)
            } else {
                text.chars().take(field.limit()).collect()
            };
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
            let fits = if field == Field::Name {
                slot.len() + c.len_utf8() <= NAME_FIELD_BYTES
            } else {
                slot.chars().count() < field.limit()
            };
            if fits {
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
    ///
    /// The list is always in the order of the games' names, whatever their case (0x0097F470, run
    /// by every list build), the pick stays with its game (0x00993B50) and the list starts at its
    /// top again.
    pub fn set_found(&mut self, mut found: Vec<FoundGame>) {
        found.sort_by_key(|g| g.name.to_lowercase());
        let picked = self.picked_game().map(|g| g.addr.clone());
        self.picked = picked.and_then(|addr| found.iter().position(|g| g.addr == addr));
        self.found = found;
        self.browse_first = 0;
        self.browse_drag = None;
        self.rebuild();
    }

    fn picked_game(&self) -> Option<&FoundGame> {
        self.found.get(self.picked?)
    }

    /// The rows the browser's page shows.
    fn browser_rows(&self) -> usize {
        if self.net_notice.is_some() {
            BROWSER_ROWS_NOTICE
        } else {
            BROWSER_ROWS
        }
    }

    /// The browser's first shown row (the `mp.first` probe).
    pub fn browse_first(&self) -> usize {
        self.browse_first
    }

    fn browse_to(&mut self, first: usize) {
        let last = self.found.len().saturating_sub(self.browser_rows());
        let first = first.min(last);
        if first != self.browse_first {
            self.browse_first = first;
            self.rebuild();
        }
    }

    /// The browser's scroll bar, while its rows do not fit.
    fn browser_bar(&self) -> Option<ScrollBarParts> {
        let (x, y, h) = BROWSER_BAR;
        (self.page == Page::Browser && self.found.len() > self.browser_rows())
            .then(|| ScrollBarParts::of_height(x, y, h))
    }

    /// What the pointer is on in the browser's scroll bar; `None` off it.
    fn browser_bar_hit(&self, x: i32, y: i32) -> Option<ScrollHit> {
        let parts = self.browser_bar()?;
        let (rows, page) = (self.found.len(), self.browser_rows());
        let hit = scrollbar::hit(&parts, x, y, self.browse_first, rows, page);
        hit.is_bar().then_some(hit)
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
        self.net_first = 0;
        self.rebuild();
    }

    pub fn net_notice(&self) -> Option<&str> {
        self.net_notice.as_deref()
    }

    /// Whether `name` is one of the games the LAN list holds: a host by that name is refused
    /// with the message 0x1B78 "A game with this name already exists" (0x00994C60 cases 5 and
    /// 6: the typed name compared by 0x00783A60 with each listed game's). The message goes on
    /// the screen's notice line (ours: the lobby's message box UI-01-219 is not drawn).
    pub fn refuse_duplicate_name(&mut self, name: &str) -> bool {
        if !self.found.iter().any(|g| g.name == name) {
            return false;
        }
        self.net_notice = Some(self.texts.name_exists.clone());
        self.net_first = 0;
        self.rebuild();
        true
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
        self.sync_seats();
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
            levels: (0..self.slots.len()).map(|i| self.seat_level(i)).collect(),
            races: (0..self.slots.len()).map(|i| self.seat_race(i)).collect(),
            // Without a hero of the step (a created or imported avatar) or a ready-made hero
            // picked ([`FreeGamePanel::choose_first_ready_made`]), the first ready-made hero
            // stands in (UI-01-327).
            template: self
                .template
                .or(self.hero.is_none().then_some(0))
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
        if self.maps.get(self.selected).is_none() {
            self.slots.clear();
            return;
        }
        self.slots = (0..self.seats.len())
            .map(|i| match i {
                0 => SlotKind::Human,
                // A listed map takes no computer seat at all (`computer_seats_offered`).
                _ => SlotKind::Closed,
            })
            .collect();
        self.levels = vec![None; self.slots.len()];
        self.races = vec![None; self.slots.len()];
    }

    // ----- input ---------------------------------------------------------------------------

    pub fn pointer_move(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        if let (Some((grab, first)), Some(parts)) = (self.browse_drag, self.browser_bar()) {
            let (rows, page) = (self.found.len(), self.browser_rows());
            self.browse_to(scrollbar::drag(&parts, first, rows, page, grab, y));
            return;
        }
        self.kept.pointer(x, y, None);
        self.refresh_hint();
    }

    /// The text of the hint bar now, empty while no control with a tooltip is under the pointer.
    pub fn hover_hint(&self) -> &str {
        &self.hint
    }

    /// Put the tooltip of the control under the pointer into the hint bar; only a change
    /// rebuilds.
    fn refresh_hint(&mut self) {
        let tree = self.kept.tree();
        let hint = tree.hover().and_then(|id| tree.node(id)).map_or("", |n| {
            match n.name().strip_prefix("btChoose_ChooseChar") {
                Some(i) => i
                    .parse::<usize>()
                    .ok()
                    .and_then(|i| self.texts.ready_made.get(i))
                    .map_or("", String::as_str),
                None => self.texts.hints.of(n.name()),
            }
        });
        if hint != self.hint {
            self.hint = hint.to_string();
            self.rebuild();
        }
    }

    pub fn pointer_down(&mut self, x: i32, y: i32) {
        self.pointer = (x, y);
        if let Some(hit) = self.browser_bar_hit(x, y) {
            if hit == ScrollHit::Thumb {
                self.browse_drag = Some((y, self.browse_first));
            } else {
                let (rows, page) = (self.found.len(), self.browser_rows());
                self.browse_to(scrollbar::step_grid(hit, self.browse_first, rows, page));
            }
            return;
        }
        self.kept.pointer(x, y, Some(true));
    }

    pub fn pointer_up(&mut self, x: i32, y: i32) -> Option<FreeGameEvent> {
        self.pointer = (x, y);
        if self.browse_drag.take().is_some() || self.browser_bar_hit(x, y).is_some() {
            return None;
        }
        let action = self.kept.pointer(x, y, Some(false))?;
        self.act(action)
    }

    /// Mouse wheel over the screen: positive scrolls the list down.
    pub fn wheel(&mut self, rows: i32) {
        if self.page == Page::Setup {
            self.scroll_by(rows);
        } else if self.page == Page::Browser {
            let by = usize::try_from(rows.unsigned_abs()).unwrap_or(0);
            self.browse_to(if rows < 0 {
                self.browse_first.saturating_sub(by)
            } else {
                self.browse_first.saturating_add(by)
            });
        } else if self.page == Page::Stage && self.lobby.is_some() {
            let step = rows.signum();
            self.net_first = if step < 0 {
                self.net_first.saturating_sub(1)
            } else {
                self.net_first + usize::from(step > 0)
            };
            self.rebuild();
        }
    }

    /// Up/Down move the map selection on the setup page, the picked game on the browser.
    pub fn step_selection(&mut self, delta: i32) {
        match self.page {
            Page::Setup if !self.maps.is_empty() => {
                let len = self.maps.len() as i32;
                let at = if self.selected >= self.maps.len() {
                    if delta < 0 {
                        len - 1
                    } else {
                        0
                    }
                } else {
                    (self.selected as i32 + delta).clamp(0, len - 1)
                };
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
                // The picked row stays in the page.
                let page = self.browser_rows();
                self.browse_first = self.browse_first.clamp((at + 1).saturating_sub(page), at);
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
            Some(Field::Password) | Some(Field::Name) => {
                self.focus = None;
                self.rebuild();
                return None;
            }
            None => {}
        }
        self.act(match self.page {
            Page::Setup => FreeGameAction::Accept,
            Page::Stage => FreeGameAction::Start,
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
                if self.maps.get(self.selected).is_some() {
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
                self.net_first = 0;
                self.page = if self.page == Page::Browser {
                    Page::Setup
                } else {
                    // The browser searches as it opens.
                    event = Some(FreeGameEvent::Refresh);
                    Page::Browser
                };
            }
            FreeGameAction::Browse => {}
            FreeGameAction::Host if multiplayer && self.maps.get(self.selected).is_some() => {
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
            FreeGameAction::NetDetails => {
                self.net_details = !self.net_details;
                self.net_first = 0;
            }
            FreeGameAction::NetMore => self.net_first = self.next_net_page(),
            FreeGameAction::SelectMap(i) => {
                self.select_map(i);
                return None;
            }
            FreeGameAction::ScrollUp => self.scroll_by(-3),
            FreeGameAction::ScrollDown => self.scroll_by(3),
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
                // The last type's search and its line are not the new one's.
                self.net_notice = None;
                self.set_found(Vec::new());
                return Some(FreeGameEvent::Network(mode));
            }
            Combo::PlayerLimit => {
                let limit = u8::try_from(n.saturating_add(2)).unwrap_or(2).clamp(2, 8);
                if limit != self.player_limit && self.lobby.is_none() {
                    self.player_limit = limit;
                    self.limits_changed();
                }
                return None;
            }
            Combo::TeamLimit => {
                if self.lobby.is_some() {
                    let limit = self.stage_team_limits().get(n).copied()?;
                    return Some(FreeGameEvent::TeamLimit(limit));
                }
                let limit = u8::try_from(n.saturating_add(2)).unwrap_or(2).clamp(2, 4);
                if limit != self.team_limit {
                    self.team_limit = limit;
                    self.limits_changed();
                }
                return None;
            }
            Combo::Team(seat) => {
                return Some(FreeGameEvent::Team {
                    seat,
                    team: u8::try_from(n).unwrap_or(0),
                })
            }
            Combo::Level(seat) => {
                let level = u8::try_from(n).unwrap_or(0).min(3);
                if !self
                    .levels_built
                    .get(usize::from(level))
                    .copied()
                    .unwrap_or(false)
                {
                    return None;
                }
                if self.lobby.is_some() {
                    return Some(FreeGameEvent::SeatLevel { seat, level });
                }
                if let Some(slot) = self.levels.get_mut(seat) {
                    *slot = Some(level);
                }
                return None;
            }
            Combo::Race(seat) => {
                let race = self.race_choices.get(n)?.0;
                if self.lobby.is_some() {
                    return Some(FreeGameEvent::SeatRace { seat, race });
                }
                self.set_seat_race(seat, race);
                return None;
            }
            Combo::SeatStart(seat) => {
                return (n < self.slots.len() && self.start_free(seat, n) && n != seat)
                    .then_some(FreeGameEvent::SeatStart { seat, to: n });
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
            Combo::Network
            | Combo::PlayerLimit
            | Combo::TeamLimit
            | Combo::Team(_)
            | Combo::Level(_)
            | Combo::Race(_)
            | Combo::SeatStart(_) => {}
            Combo::Difficulty => self.difficulty = u8::try_from(n.min(3)).unwrap_or(1),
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
        // The race goes with the player, not with the start (FACTION-02-4).
        if to < self.races.len() && at < self.races.len() {
            self.races.swap(at, to);
        }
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
            // The browser has no drop-downs.
            Page::Browser => {}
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
                // The host page's limits (LAN / Internet only; the single free game has the
                // fixed player limit 1 and hides the team limit, UI-01-66): player limit 2..=8
                // (`cbPlayerLimit_LANHost`, 0x19C1) and team limit 2..=4
                // (`cbTeamLimit_LANHost`, 0x19C2). They filter the map list (0x0099D3E0).
                if self.net != NetMode::Single {
                    out.push((
                        Combo::PlayerLimit,
                        ComboBox::new(
                            Rect::new(90, LIMIT_BOX_Y, 149, ENTRY_H),
                            (2..=8).map(|n| n.to_string()).collect(),
                            usize::from(self.player_limit.clamp(2, 8) - 2),
                        ),
                        self.art.box_.clone(),
                        "cbPlayerLimit".to_string(),
                    ));
                    out.push((
                        Combo::TeamLimit,
                        ComboBox::new(
                            Rect::new(293, LIMIT_BOX_Y, 149, ENTRY_H),
                            (2..=4).map(|n| n.to_string()).collect(),
                            usize::from(self.team_limit.clamp(2, 4) - 2),
                        ),
                        self.art.box_.clone(),
                        "cbTeamLimit".to_string(),
                    ));
                }
            }
            Page::Stage if self.lobby.is_some() => {
                self.lobby_combos(&mut out);
                self.level_combos(&mut out);
                self.race_combos(&mut out);
            }
            Page::Stage => {
                // `cbStartpoint`: the map's seats, the human's choice. The engine's box sat
                // above the grid (501, 113, 361, 29); since owner 2026-12-03 it stands in the
                // human's own row of the Startpoint column, like every other seat's control
                // (ours, UI-01-328).
                if let Some(at) = self.human_seat() {
                    out.push((
                        Combo::Startpoint,
                        ComboBox::new(
                            seat_rect(501, at, self.seats.len(), SEAT_BOX_X as u32 - 501 - 8),
                            self.seats.iter().map(|s| s.label.clone()).collect(),
                            at,
                        )
                        .fitted(),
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
                            seat_rect(SEAT_BOX_X, i, n, 149),
                            self.texts.seat_kinds.to_vec(),
                            usize::from(*kind == SlotKind::Closed),
                        ),
                        self.art.box_.clone(),
                        format!("cbSeat{i}"),
                    ));
                }
                self.level_combos(&mut out);
                self.race_combos(&mut out);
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
    /// player holds), teams and starts (its own seat and the computer seats); a joiner's own team
    /// and start. A row is a start of the map: picking another moves the player to that row.
    fn lobby_combos(&self, out: &mut Vec<(Combo, ComboBox, Skin, String)>) {
        let Some(lobby) = &self.lobby else {
            return;
        };
        let n = self.slots.len();
        let starts: Vec<String> = self.seats.iter().map(|s| s.label.clone()).collect();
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
                        seat_rect(SEAT_BOX_X, i, n, 149),
                        self.texts.lobby_kinds.to_vec(),
                        usize::from(wire.min(2)),
                    ),
                    self.art.box_.clone(),
                    format!("cbSeat{i}"),
                ));
            }
            let own_choice = mine || (lobby.hosting && wire == 1);
            if own_choice && starts.len() == n {
                out.push((
                    Combo::SeatStart(i),
                    ComboBox::new(
                        seat_rect(501, i, n, SEAT_BOX_X as u32 - 501 - 8),
                        starts.clone(),
                        i,
                    )
                    .greyed((0..n).map(|to| !self.start_free(i, to)).collect())
                    .fitted(),
                    self.art.box_wide.clone(),
                    format!("cbStart{i}"),
                ));
            }
            if own_choice && lobby.team_limit > 0 {
                out.push((
                    Combo::Team(i),
                    ComboBox::new(
                        seat_rect(TEAM_BOX.0, i, n, TEAM_BOX.1),
                        teams.clone(),
                        usize::from(lobby.teams.get(i).copied().unwrap_or(0)).min(teams.len() - 1),
                    )
                    .fitted(),
                    self.art.box_.clone(),
                    format!("cbTeam{i}"),
                ));
            }
        }
        // The host's team limit on a versus map (MAP-01-15, `cbTeamLimit_LANHost`, 0x00994120
        // case 1): the sections the map has (The_Pit: 2 or 4 teams, no 3). Changing it rebuilds
        // the seats from the section of the new limit. A joiner follows the host's setup.
        if lobby.hosting {
            let limits = self.stage_team_limits();
            if !limits.is_empty() {
                let current = limits
                    .iter()
                    .position(|l| *l == lobby.team_limit)
                    .unwrap_or(0);
                out.push((
                    Combo::TeamLimit,
                    ComboBox::new(
                        Rect::new(
                            STAGE_TEAM_LIMIT.0,
                            STAGE_TEAM_LIMIT.1,
                            STAGE_TEAM_LIMIT.2,
                            ENTRY_H,
                        ),
                        limits.iter().map(u8::to_string).collect(),
                        current,
                    ),
                    self.art.box_.clone(),
                    "cbTeamLimit".to_string(),
                ));
            }
        }
    }

    /// Whether the occupant of `seat` can take start `to` (FACTION-02-6): its own, or one no other
    /// player holds.
    fn start_free(&self, seat: usize, to: usize) -> bool {
        seat == to
            || !matches!(
                self.slots.get(to),
                Some(SlotKind::Human | SlotKind::Remote { .. })
            )
    }

    /// The seats a computer plays whose difficulty this player may set: the single game's
    /// computer seats, and the host's in a lobby.
    fn level_seats(&self) -> Vec<usize> {
        match &self.lobby {
            Some(lobby) if !lobby.hosting => Vec::new(),
            Some(lobby) => (0..self.slots.len())
                .filter(|i| lobby.kinds.get(*i) == Some(&1))
                .collect(),
            None => (0..self.slots.len())
                .filter(|i| self.slots.get(*i) == Some(&SlotKind::Computer))
                .collect(),
        }
    }

    /// The names of the four difficulties as a seat's list shows them: a level that is not built
    /// says so.
    fn level_names(&self) -> Vec<String> {
        self.texts
            .levels
            .iter()
            .zip(self.levels_built)
            .map(|(name, built)| {
                if built {
                    name.clone()
                } else {
                    crate::own_text::tr_with(NOT_BUILT, name)
                }
            })
            .collect()
    }

    fn level_width(&self) -> u32 {
        if self.races_offered() {
            LEVEL_BOX_RACES
        } else {
            LEVEL_BOX.1
        }
    }

    fn level_combos(&self, out: &mut Vec<(Combo, ComboBox, Skin, String)>) {
        let n = self.slots.len();
        for i in self.level_seats() {
            out.push((
                Combo::Level(i),
                ComboBox::new(
                    seat_rect(LEVEL_BOX.0, i, n, self.level_width()),
                    self.level_names(),
                    usize::from(self.seat_level(i)),
                )
                .greyed(self.levels_built.iter().map(|b| !b).collect())
                .fitted(),
                self.art.box_.clone(),
                format!("cbLevel{i}"),
            ));
        }
    }

    /// The seats whose race this player may choose (FACTION-02-4): the single game's human and
    /// computer seats; in a lobby each player sets its own seat, and the host also the computer
    /// seats and the open seats nobody has taken yet (the setup's seat byte carries it).
    fn race_seats(&self) -> Vec<usize> {
        if !self.races_offered() {
            return Vec::new();
        }
        (0..self.slots.len())
            .filter(|i| {
                let kind = self.slots.get(*i).copied().unwrap_or(SlotKind::Closed);
                match &self.lobby {
                    Some(lobby) if lobby.hosting => {
                        !matches!(kind, SlotKind::Remote { .. })
                            && lobby.kinds.get(*i).is_some_and(|k| *k != 2)
                    }
                    Some(_) => kind == SlotKind::Human,
                    None => matches!(kind, SlotKind::Human | SlotKind::Computer),
                }
            })
            .collect()
    }

    /// A race's name as the Race column shows it.
    fn race_name(&self, race: u8) -> String {
        self.race_choices
            .iter()
            .find(|(r, _)| *r == race)
            .map(|(_, name)| name.clone())
            .unwrap_or_default()
    }

    fn race_combos(&self, out: &mut Vec<(Combo, ComboBox, Skin, String)>) {
        let n = self.slots.len();
        let names: Vec<String> = self
            .race_choices
            .iter()
            .map(|(_, s)| clip_chars(s, RACE_CHARS))
            .collect();
        for i in self.race_seats() {
            let race = self.seat_race(i);
            let at = self
                .race_choices
                .iter()
                .position(|(r, _)| *r == race)
                .unwrap_or(0);
            out.push((
                Combo::Race(i),
                ComboBox::new(seat_rect(RACE_BOX.0, i, n, RACE_BOX.1), names.clone(), at).fitted(),
                self.art.box_.clone(),
                format!("cbRace{i}"),
            ));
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
        self.kept
            .tree_mut()
            .sync_from_screen_keeping_pressed(&screen);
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
            Page::Browser => self.build_browser(&mut w),
        }
        // `<>HintExtPreMulti`: the page's hint bar.
        if !self.hint.is_empty() {
            w.push(Widget::Label(Label {
                name: "HintExtPreMulti".to_string(),
                rect: HINT_RECT,
                text: self.hint.clone(),
                font: LABEL_FONT,
                align: Align::Left,
                colour: GOLD,
            }));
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
    /// (the level). A picked ready-made hero shows its template's name and level; otherwise the
    /// hero of the step (the created or imported avatar).
    fn hero_lines(&self, w: &mut Vec<Widget<FreeGameAction>>, at: (i32, i32), width: u32) {
        let (name, detail) = self
            .template
            .and_then(|i| self.template_info.get(i))
            .or(self.hero.as_ref())
            .map_or((String::new(), String::new()), |h| {
                (h.name.clone(), h.detail.clone())
            });
        let first = detail.lines().next().unwrap_or_default();
        // The column's own width: a long name is clipped with an ellipsis rather than running
        // out of its box (the 150 px column is about 21 label characters at the smallest font).
        let chars = usize::try_from(width / 7).unwrap_or(21).max(8);
        let text = format!("{}\n{}", clip_chars(&name, chars), clip_chars(first, chars));
        Self::lines(w, "lbMaincharInfo", at, width, &text, WHITE);
    }

    fn build_setup(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        let (settings, list) = (
            self.art.settings_border.clone(),
            self.art.list_border.clone(),
        );
        // The join target and the password (`cntLANHost` top: labels right-aligned to x = 347,
        // baselines 90 and 134, the name fields at x = 351): only an online type has a use for
        // them.
        let multiplayer = self.net != NetMode::Single;
        if multiplayer {
            // The name this side announces (OURS: the engine had no field and used the machine's
            // user name), above the join target and the password. The 33-px fields stack with a
            // 2-px gap (tops 32, 67, 102) so the first clears the centred title (rect ends at
            // y 29) and the last clears the settings box at y 162; the join row keeps the
            // engine's place (351, 67), baseline 90.
            self.text_field(w, Field::Name, "Name_LANHost", (351, 32), true);
            Self::label(
                w,
                "lbSubHeaderPlayerName",
                147,
                55,
                200,
                self.texts.name_label.clone(),
                Align::Right,
                WHITE,
            );
            self.text_field(w, Field::Address, "Game_LANHost", (351, 67), true);
            self.text_field(w, Field::Password, "Password_LANHost", (351, 102), true);
            Self::label(
                w,
                "lbSubHeaderGame",
                147,
                90,
                200,
                self.texts.join_at.clone(),
                Align::Right,
                WHITE,
            );
            Self::label(
                w,
                "lbSubHeaderPassword",
                147,
                125,
                200,
                self.texts.password.clone(),
                Align::Right,
                WHITE,
            );
        }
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
        // The current avatar and the way to another one (the creation screen).
        self.hero_lines(w, SETUP_HERO_LINES, 150);
        let gold = Arc::clone(&self.art.gold);
        self.button(
            w,
            "btChangeAvatar",
            Rect::new(CHANGE_AVATAR_AT.0, CHANGE_AVATAR_AT.1, 154, 32),
            &gold,
            tr(CHANGE_AVATAR),
            FreeGameAction::CreateHero,
            true,
        );
        // `cbDifficulty`'s header: the free game's own row.
        Self::label(
            w,
            "lbSubHeaderDifficulty",
            94,
            DIFFICULTY_BOX_Y - 4,
            190,
            self.texts.difficulty.clone(),
            Align::Left,
            WHITE,
        );
        // The host page's limits' headers (LAN / Internet only), above their boxes.
        if multiplayer {
            for (x, name, text) in [
                (94, "lbSubHeaderPlayerLimit", &self.texts.player_limit),
                (297, "lbSubHeaderTeamLimit", &self.texts.team_limit),
            ] {
                Self::label(
                    w,
                    name,
                    x,
                    LIMIT_BOX_Y - 4,
                    142,
                    text.clone(),
                    Align::Left,
                    WHITE,
                );
            }
        }
        // An online type's buttons, stacked under the network row.
        if multiplayer {
            let lan = self.net == NetMode::Lan;
            let buttons = [
                (
                    "btCreateGame_LANClient",
                    self.texts.create.clone(),
                    FreeGameAction::Host,
                ),
                (
                    "btJoin_LANClient",
                    self.texts.join.clone(),
                    FreeGameAction::Join,
                ),
                (
                    "btBrowse_LANClient",
                    self.texts.browse.clone(),
                    FreeGameAction::Browse,
                ),
            ];
            // The browser lists the games of the local network only.
            let shown = buttons
                .into_iter()
                .filter(|(_, _, a)| lan || *a != FreeGameAction::Browse);
            for (n, (name, caption, action)) in shown.enumerate() {
                self.button(
                    w,
                    name,
                    Rect::new(88, ONLINE_TOP + n as i32 * ONLINE_PITCH, 154, 32),
                    &gold,
                    caption,
                    action,
                    true,
                );
            }
        }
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
            if !multiplayer || self.net_notice.is_none() {
                for (i, (line, colour)) in self.info_rows(map).into_iter().enumerate() {
                    if line.is_empty() {
                        continue;
                    }
                    Self::label(
                        w,
                        &format!("lbMapInfo_LANHost{i}"),
                        INFO.0,
                        INFO.1 + 14 + i as i32 * 20,
                        INFO.2,
                        line,
                        Align::Left,
                        colour,
                    );
                }
            }
        }
        if multiplayer {
            self.setup_notice(w);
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
        // The name, the direct-join field and the lobby password (the client page's own boxes),
        // stacked as on the host page: tops 32, 67, 102, baselines 55, 90, 125.
        self.text_field(w, Field::Name, "Name_LANClient", (351, 32), true);
        Self::label(
            w,
            "lbSubHeaderPlayerName_LANClient",
            147,
            55,
            200,
            self.texts.name_label.clone(),
            Align::Right,
            WHITE,
        );
        self.text_field(w, Field::Address, "Game_LANClient", (351, 67), true);
        self.text_field(w, Field::Password, "Password_LANClient", (351, 102), true);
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
            125,
            200,
            self.texts.password.clone(),
            Align::Right,
            WHITE,
        );
        // The column heads (`0x19A2`, `0x19A3`, `0x19A4`, `0x19A5`, `0x1C31`); the lock column's
        // is blank.
        let [wide, narrow, _] = self.art.column.clone();
        let heads = self.texts.browse_heads.clone();
        for (i, (x, width)) in BROWSER_HEADS.into_iter().enumerate() {
            self.button(
                w,
                &format!("btHead_LANClient{i}"),
                Rect::new(x, BROWSER_HEAD_Y, width, 26),
                if i < 2 { &wide } else { &narrow },
                heads.get(i).cloned().unwrap_or_default(),
                FreeGameAction::CloseLists,
                false,
            );
        }
        let clear = Arc::clone(&self.art.clear);
        let page = self.browser_rows();
        let left = BROWSER_CELLS[0].0;
        let width = u32::try_from(BROWSER_RIGHT - left).unwrap_or(0);
        let shown: Vec<(usize, FoundGame)> = self
            .found
            .iter()
            .cloned()
            .enumerate()
            .skip(self.browse_first)
            .take(page)
            .collect();
        for (row, (n, game)) in shown.into_iter().enumerate() {
            let y = BROWSER_TOP + row as i32 * ROW_H;
            let rect = Rect::new(left, y, width, ROW_H as u32);
            if self.picked == Some(n) {
                w.push(Widget::Image(Image {
                    name: "imgBrowserPicked".to_string(),
                    rect,
                    skin: self.art.picked.clone(),
                }));
            }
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
                game.ping_ms.to_string(),
                STATUS_GLYPH.to_string(),
                if game.password {
                    self.texts.lock.clone()
                } else {
                    String::new()
                },
            ];
            for (col, (cell, (x, width, align))) in cells.into_iter().zip(BROWSER_CELLS).enumerate()
            {
                let colour = match (col, game.compatible) {
                    (4, true) => STATUS_GOOD,
                    (4, false) => STATUS_BAD,
                    _ => WHITE,
                };
                Self::label(
                    w,
                    &format!("lbBrowser{col}_{row}"),
                    x,
                    y + 15,
                    width,
                    cell,
                    align,
                    colour,
                );
            }
            self.button(
                w,
                &format!("btBrowser{row}"),
                rect,
                &clear,
                "",
                FreeGameAction::PickGame(n),
                true,
            );
        }
        if let Some(parts) = self.browser_bar() {
            let rows = self.found.len();
            let (thumb_y, thumb_h) = scrollbar::thumb(&parts, self.browse_first, rows, page);
            let thumb = Rect::new(
                parts.track.0,
                thumb_y,
                parts.track.2,
                u32::try_from(thumb_h).unwrap_or(0),
            );
            let (x, y, w_, h) = parts.bar;
            for (name, rect, skin) in [
                ("sbLANClient", Rect::new(x, y, w_, h), &self.art.bar.border),
                ("sbLANClientThumb", thumb, &self.art.bar.bar),
            ] {
                if let Some(skin) = skin {
                    w.push(Widget::Stretched(Image {
                        name: name.to_string(),
                        rect,
                        skin: skin.clone(),
                    }));
                }
            }
        }
        let bottom = self.browser_bottom();
        if let Some(notice) = self.net_notice.clone() {
            let room = usize::try_from((BROWSER_NOTE - 8 - bottom) / ROW_H).unwrap_or(0);
            self.paged_notice(
                w,
                "lbBrowserNotice",
                &wrap(&notice, 96),
                (BROWSER_CELLS[0].0, bottom + 15),
                860,
                room,
            );
        }
        for (n, line) in wrap(&self.texts.browse_note, 96)
            .into_iter()
            .take(2)
            .enumerate()
        {
            Self::label(
                w,
                &format!("lbBrowserNote{n}"),
                BROWSER_CELLS[0].0,
                BROWSER_NOTE + n as i32 * 20 + 15,
                860,
                line,
                Align::Left,
                GREY,
            );
        }
        // The page's buttons: Join the picked game, Refresh, and the frame's own Back (which
        // returns to the setup page, where Create game is).
        // Join is off while a game with a red Status is picked (0x0098EB90). The engine switches it
        // off for a full game too; ours does not, because a running game answers as full and a
        // player who lost it joins it again from here.
        let gold = Arc::clone(&self.art.gold);
        let joinable = self.picked_game().is_none_or(|g| g.compatible);
        for (x, name, caption, action, on) in [
            (
                313,
                "btJoin_LANClientPage",
                self.texts.join.clone(),
                FreeGameAction::Join,
                joinable,
            ),
            (
                517,
                "btRefresh_LANClientPage",
                self.texts.refresh.clone(),
                FreeGameAction::Refresh,
                true,
            ),
        ] {
            self.button(
                w,
                name,
                Rect::new(x, 630, 154, 32),
                &gold,
                caption,
                action,
                on,
            );
        }
        self.nav(w, false);
    }

    /// Where the network line under the browser's rows starts.
    fn browser_bottom(&self) -> i32 {
        BROWSER_TOP + self.found.len().min(self.browser_rows()) as i32 * ROW_H + 8
    }

    /// The setup page's network line (a join's refusal, the first-run firewall notice), in the
    /// map info's place under the preview (the map list marks the chosen map).
    fn setup_notice(&mut self, w: &mut Vec<Widget<FreeGameAction>>) {
        if let Some(notice) = self.net_notice.clone() {
            self.paged_notice(
                w,
                "lbNetNotice",
                &wrap(&notice, 32),
                (INFO.0, INFO.1 + 15),
                INFO.2,
                SETUP_NOTICE_ROWS,
            );
        }
    }

    /// A network line's wrapped rows in `room` rows from the baseline `at.1`: all of them when they
    /// fit, else a page of them over a More mark that goes on to the next (nothing is cut away,
    /// MP-01-33).
    fn paged_notice(
        &mut self,
        w: &mut Vec<Widget<FreeGameAction>>,
        name: &str,
        lines: &[String],
        at: (i32, i32),
        width: u32,
        room: usize,
    ) {
        let more = lines.len() > room;
        let rows = if more { room.saturating_sub(1) } else { room };
        let (shown, _) = netbox::page(lines.len(), self.net_first, rows);
        let rows = rows.max(1);
        let text: Vec<&str> = lines
            .get(shown)
            .unwrap_or_default()
            .iter()
            .map(String::as_str)
            .collect();
        Self::lines(w, name, at, width, &text.join("\n"), GREY);
        if more {
            let base = at.1 + (if room > 1 { rows as i32 } else { 1 }) * ROW_H;
            Self::label(
                w,
                &format!("{name}More"),
                at.0,
                base,
                width,
                tr(netbox::MORE),
                Align::Left,
                GOLD,
            );
            let clear = Arc::clone(&self.art.clear);
            self.button(
                w,
                &format!("bt{name}More"),
                Rect::new(at.0, base - BASELINE_UP, width, ROW_H as u32),
                &clear,
                "",
                FreeGameAction::NetMore,
                true,
            );
        }
    }

    /// The first row of the page after the one shown (the first page after the last).
    fn next_net_page(&self) -> usize {
        match self.page {
            Page::Stage => {
                let Some(lobby) = &self.lobby else {
                    return 0;
                };
                let rows = self.net_rows(lobby).len();
                let room = Self::net_room(lobby);
                netbox::page(rows, self.net_first, room).0.end % rows.max(1)
            }
            Page::Setup | Page::Browser => {
                let Some(notice) = &self.net_notice else {
                    return 0;
                };
                let (width, room) = if self.page == Page::Browser {
                    let bottom = self.browser_bottom();
                    (
                        96,
                        usize::try_from((BROWSER_NOTE - 8 - bottom) / ROW_H).unwrap_or(0),
                    )
                } else {
                    (32, SETUP_NOTICE_ROWS)
                };
                let lines = wrap(notice, width).len();
                netbox::page(lines, self.net_first, room.saturating_sub(1))
                    .0
                    .end
                    % lines.max(1)
            }
        }
    }

    /// The rows of the network box under the code: the box's own, with the lobby's role, map,
    /// difficulty, team limit and waiting line between the router's lines and the notes.
    fn net_rows(&self, lobby: &LobbyView) -> Vec<(String, Tone)> {
        let mut game = format!(
            "{} - {}, {}",
            tr(if lobby.hosting { HOSTING } else { JOINED }),
            lobby.map_stem.clone().unwrap_or_default(),
            self.texts.levels[usize::from(self.difficulty.min(3))]
        );
        if lobby.team_limit > 0 {
            game.push_str(&format!(", {}: {}", tr(TEAMS), lobby.team_limit));
        }
        let mut status: Vec<String> = lobby.waiting.clone().into_iter().collect();
        status.push(game);
        lobby.net.rows(&status, self.net_details)
    }

    /// The rows one page of the network box holds.
    fn net_room(lobby: &LobbyView) -> usize {
        netbox::PAGE_ROWS + if lobby.code.is_some() { 0 } else { 2 }
    }

    /// The lobby's network box (MP-01-33): the join code and its Copy button on top, the
    /// rows under it, Details and More in the button bar.
    fn network_box(&mut self, w: &mut Vec<Widget<FreeGameAction>>, lobby: &LobbyView) {
        let gold = Arc::clone(&self.art.gold);
        let (x, width) = NET_BOX;
        let mut top = NET_ROWS_TOP_NO_CODE;
        if let Some(code) = &lobby.code {
            let caption = format!("{}:", lobby.net.code_label);
            for (name, base, text, colour) in [
                ("lbNetCodeCaption", NET_CODE.0, caption, GOLD),
                ("lbNetCode", NET_CODE.1, code.clone(), WHITE),
            ] {
                Self::label(w, name, x, base, NET_CODE.2, text, Align::Left, colour);
            }
            self.button(
                w,
                "btCopyCode_LANStage",
                Rect::new(NET_COPY.0, NET_COPY.1, 154, 32),
                &gold,
                tr(netbox::COPY_CODE),
                FreeGameAction::CopyCode,
                true,
            );
            top = NET_ROWS_TOP;
        }
        let rows = self.net_rows(lobby);
        let (shown, more) = netbox::page(rows.len(), self.net_first, Self::net_room(lobby));
        for (i, (text, tone)) in rows.get(shown).unwrap_or_default().iter().enumerate() {
            let colour = match tone {
                Tone::Plain => WHITE,
                Tone::Warning => WARNING,
                Tone::Advice => ADVICE,
                Tone::Muted => GREY,
            };
            Self::label(
                w,
                &format!("lbNet{i}"),
                x,
                top + i as i32 * NET_PITCH,
                width,
                text.clone(),
                Align::Left,
                colour,
            );
        }
        if !lobby.net.details.is_empty() {
            let caption = tr(if self.net_details {
                netbox::CLOSE
            } else {
                netbox::DETAILS
            });
            self.button(
                w,
                "btNetDetails_LANStage",
                Rect::new(NET_DETAILS_X, 631, 154, 32),
                &gold,
                caption,
                FreeGameAction::NetDetails,
                true,
            );
        }
        if more {
            self.button(
                w,
                "btNetMore_LANStage",
                Rect::new(NET_MORE_X, 631, 154, 32),
                &gold,
                tr(netbox::MORE),
                FreeGameAction::NetMore,
                true,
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
        let (mut fw, fh) = skin.size();
        if field == Field::Chat {
            fw = CHAT_FIELD_W;
            w.push(Widget::Stretched(Image {
                name: format!("img{name}"),
                rect: Rect::new(at.0, at.1, fw, fh),
                skin: skin.clone(),
            }));
        } else {
            Self::image(w, &format!("img{name}"), at, &skin);
        }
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

    /// The setup page's map info (`lbMapInfo_LANHost`), one entry per line: a label in gold
    /// (`0x116`) with its value in grey (`0x117`) under it and an empty line between two blocks.
    /// A free game map shows its name, then "Race, level area" with the side and the level range
    /// of its first record (`0x009D5020`); a versus map its name and the most players and teams
    /// (`0x009D4BA0`). The engine picks by the session's free game flag; ours lists both kinds on
    /// one page, so the map's own kind picks. A text too long for a line wraps, and the empty
    /// lines go when the box would not hold it (ours).
    fn info_rows(&self, map: &MapEntry) -> Vec<(String, [u8; 3])> {
        let mut blocks = vec![(&self.texts.map_name, map.title.clone())];
        if let Some((players, teams)) = map.versus_size {
            blocks.push((&self.texts.max_players, players.to_string()));
            blocks.push((&self.texts.max_teams, teams.to_string()));
        } else {
            let tags: Vec<String> = [&map.faction, &map.level_range]
                .into_iter()
                .filter(|tag| !tag.is_empty())
                .map(|tag| tr(tag))
                .collect();
            blocks.push((&self.texts.race_level, tags.join(", ")));
        }
        let mut rows: Vec<(String, [u8; 3])> = Vec::new();
        for (label, value) in blocks {
            if !rows.is_empty() {
                rows.push((String::new(), GREY));
            }
            let label = wrap(&format!("{label}:"), INFO_CHARS);
            rows.extend(label.into_iter().map(|line| (line, GOLD)));
            let value = wrap(&value, INFO_CHARS);
            rows.extend(value.into_iter().map(|line| (line, GREY)));
        }
        if rows.len() > INFO_ROWS {
            rows.retain(|(line, _)| !line.is_empty());
        }
        rows
    }

    /// The stage's summary of the map (ours; the engine's stage shows no map text): its name, its
    /// side of the war and its level range.
    fn info_text(&self, map: &MapEntry) -> String {
        let mut text = map.title.clone();
        if !map.faction.is_empty() {
            text.push('\n');
            text.push_str(&tr(&map.faction));
        }
        if !map.level_range.is_empty() {
            let range = tr(&map.level_range);
            text.push_str(&format!("\n{}: {range}", self.texts.level));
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
        Self::image(w, "imgBorderUpper_LANStage", STAGE_FRAME_AT, &stage);
        if self.lobby.is_some() {
            let (_, height) = info.size();
            w.push(Widget::Stretched(Image {
                name: "imgBorderLower_LANStage".to_string(),
                rect: Rect::new(51, 363, LOBBY_FRAME_W, height),
                skin: info.clone(),
            }));
        } else {
            Self::image(w, "imgBorderLower_LANStage", (51, 363), &info);
        }
        let Some(map) = self.maps.get(self.selected).cloned() else {
            return;
        };
        // The human's row of controls.
        let gold = Arc::clone(&self.art.gold);
        // The "predefined Avatar" button (`btSelectPredefMainchar_LANStage`) is not drawn in the
        // single game (r60 owner order): the character screen before the stage chooses the hero
        // and the nav Back returns to it.
        // `cbTeamColor` and `cbStatus` (Ready) are multiplayer elements: the single game builds
        // them unusable (and the status one spills the frame at our scale), so r60 draws neither,
        // nor the Team column or the per-row READY text. `cbStartpoint` is the interactive box.
        // The player grid: the column headings (baseline 172) and one row per seat.
        // The engine's heading row is five `btHead_LANStage<n>` column buttons at y = 73,
        // 26 high, under the frame title (x = 62, 349, 425, 501, 862; the Player column 287 wide,
        // Startpoint 361, `0x19A4..0x19A8`): the single game shows the Player and Startpoint
        // columns (the others are multiplayer's), inert here.
        let [first, other, third] = self.art.column.clone();
        // Ping (`0x19A5`) and Team (`0x19A6`) head empty columns in the single game and are left
        // out; a lobby has teams (`0x19A6`, x = 425).
        let [_ping, team, status] = self.texts.heads.clone();
        // The Race column (ours, FACTION-02-4) in the engine's Ping column, while a faction mod
        // adds a race.
        if self.races_offered() {
            self.button(
                w,
                "btHead_LANStageRace",
                Rect::new(349, 73, 76, 26),
                &other,
                tr(RACE_HEAD),
                FreeGameAction::CloseLists,
                false,
            );
        }
        // A lobby has teams, and so has a single game on a versus map: each seat's team is the
        // team of its start (MAP-01-15).
        let seat_teams = self.seats.iter().any(|s| s.team >= 1);
        if self.lobby.is_some() || seat_teams {
            self.button(
                w,
                "btHead_LANStageTeam",
                Rect::new(425, 73, 76, 26),
                &other,
                team,
                FreeGameAction::CloseLists,
                false,
            );
        }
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
        let n = self.seats.len();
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
        let race_boxes = self.race_seats();
        let start_boxes: Vec<usize> = self
            .interactive()
            .iter()
            .filter_map(|(c, ..)| match c {
                Combo::SeatStart(i) => Some(*i),
                Combo::Startpoint => self.human_seat(),
                _ => None,
            })
            .collect();
        let races = self.races_offered();
        for (i, seat) in self.seats.iter().enumerate() {
            let base = seat_base(i, n);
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
                    tr(OPEN_SEAT)
                }
                // A closed seat's Player cell stays empty: the Status column already says
                // "Closed" and the Startpoint column names the seat, so a label here would be the
                // third copy of the same thing (owner 2026-12-03, UI-01-328).
                SlotKind::Closed => String::new(),
                SlotKind::Remote { .. } => {
                    let name = name_of(i);
                    let ready = self
                        .lobby
                        .as_ref()
                        .and_then(|l| l.ready.get(i).copied())
                        .unwrap_or(false);
                    if name.is_empty() {
                        seat.label.clone()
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
            let level_box = self.level_seats().contains(&i);
            Self::label(
                w,
                &format!("lbRow{i}"),
                65,
                base,
                if kind == SlotKind::Computer {
                    LEVEL_BOX.0 as u32 - 65 - 6
                } else if races {
                    RACE_BOX.0 as u32 - 65 - 6
                } else {
                    300
                },
                who,
                Align::Left,
                colour,
            );
            // A computer seat the player cannot set (the joiner's view) names its difficulty.
            if kind == SlotKind::Computer && !level_box {
                Self::label(
                    w,
                    &format!("lbLevel{i}"),
                    LEVEL_BOX.0,
                    base,
                    self.level_width(),
                    self.texts.levels[usize::from(self.seat_level(i))].clone(),
                    Align::Left,
                    colour,
                );
            }
            // A seat that plays and whose race this player cannot set names its race.
            if races && kind != SlotKind::Closed && !race_boxes.contains(&i) {
                Self::label(
                    w,
                    &format!("lbRace{i}"),
                    RACE_BOX.0 + 6,
                    base,
                    RACE_BOX.1 - 6,
                    self.race_name(self.seat_race(i)),
                    Align::Left,
                    colour,
                );
            }
            // The start point column: the human's is the drop-down drawn below (in its own row,
            // UI-01-328), in a lobby each start this player may choose (FACTION-02-6); a closed seat shows its seat's label greyed (owner 2026-12-03),
            // so every row says which seat it is.
            let startpoint_box = start_boxes.contains(&i);
            if !startpoint_box {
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
            }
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
                    TEAM_BOX.0 + 11,
                    base,
                    70,
                    text,
                    Align::Left,
                    TEAM_COLOURS
                        .get(usize::from(team))
                        .copied()
                        .unwrap_or(WHITE),
                );
            } else if seat_teams && !team_box {
                // The single game on a versus map: the seat's team from its start (MAP-01-15),
                // shown on every row (a closed row is greyed by the cell's colour above).
                let team = seat.team;
                let text = if team == 0 {
                    "-".to_string()
                } else {
                    format!("{} {team}", self.texts.team)
                };
                Self::label(
                    w,
                    &format!("lbTeam{i}"),
                    TEAM_BOX.0 + 11,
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
        let summary = format!(
            "{}\n{}: {}",
            self.info_text(&map),
            self.texts.difficulty,
            self.texts.levels[usize::from(self.difficulty.min(3))],
        );
        if let Some(lobby) = self.lobby.clone() {
            // The network box takes the summary's and the map picture's place; the chat has its
            // own column under the hero.
            self.network_box(w, &lobby);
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
                CHAT_FIELD_W - 4,
                &chat.join("\n"),
                GREY,
            );
            Self::label(
                w,
                "lbChatHeader",
                270,
                CHAT_HEADER,
                CHAT_FIELD_W - 4,
                self.texts.chat.clone(),
                Align::Left,
                GOLD,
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
            } else if !self.stage_team_limits().is_empty() {
                // The host's team limit on a versus map (MAP-01-15): its combo sits here.
                Self::label(
                    w,
                    "lbSubHeaderTeamLimit",
                    213,
                    STAGE_TEAM_LIMIT.1 - 4,
                    154,
                    self.texts.team_limit.clone(),
                    Align::Left,
                    WHITE,
                );
            }
        } else {
            let summary = wrap(&summary, SUMMARY_CHARS).join("\n");
            Self::lines(w, "lbSummary", (470, 420), 260, &summary, WHITE);
            if let Some(tex) = &map.preview {
                let skin = Skin::from_texture(
                    &map.stem,
                    Arc::clone(tex),
                    STAGE_SHOT_SIZE,
                    STAGE_SHOT_SIZE,
                );
                Self::image(w, "imgMapShot_LANStage", STAGE_SHOT, &skin);
            }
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

    #[test]
    fn a_level_that_is_not_built_is_not_offered() {
        assert_eq!(pickable_level(&[true; 4], 3), 3);
        let one = [false, true, false, false];
        for wanted in 0..4 {
            assert_eq!(pickable_level(&one, wanted), 1);
        }
        assert_eq!(pickable_level(&[true, false, true, false], 3), 2);
    }

    /// UI-01-375: the LAN lobby's name field takes the name this side announces,
    /// bounded to the lobby wire's player-name size (sf_net::lobby::MAX_NAME, 64 bytes), never
    /// splitting a character; the shell seeds its default when the screen opens.
    #[test]
    fn the_lobby_name_field_takes_a_name_up_to_the_wire_bound() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, false);
        assert_eq!(
            p.field(Field::Name),
            "",
            "empty until the shell seeds the default"
        );
        p.set_field(Field::Name, "Alicia");
        assert_eq!(p.field(Field::Name), "Alicia");
        p.act(FreeGameAction::Focus(Field::Name));
        for _ in 0..80 {
            p.text('x');
        }
        assert_eq!(
            p.field(Field::Name).len(),
            NAME_FIELD_BYTES,
            "64 bytes: the lobby wire's bound"
        );
        p.set_field(Field::Name, &"\u{e9}".repeat(40));
        assert_eq!(
            p.field(Field::Name),
            "\u{e9}".repeat(32),
            "64 bytes, never half a character"
        );
        p.act(FreeGameAction::Focus(Field::Name));
        p.text('\u{e9}');
        assert_eq!(p.field(Field::Name).len(), 64, "full");
        p.backspace();
        p.text('a');
        assert_eq!(
            p.field(Field::Name).len(),
            63,
            "an ASCII letter fits the 63 bytes left"
        );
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
                    versus_size: (i == 7).then_some((4, 2)),
                    seats: (0..2 + i % 3)
                        .map(|s| SeatInfo {
                            label: format!("Humans {}", s + 1),
                            race: 1,
                            cell: (10 + s as u16, 20),
                            one_race: true,
                            team: 0,
                        })
                        .collect(),
                    preview: preview.clone(),
                    coop: i % 4 == 0,
                    race_starts: i != 5,
                    teams: Default::default(),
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

    /// MAP-01-15 (versus226 follow-up): the stage frame's real line positions, read from the
    /// art `ui_bgr_multiplayer_stage_border` (902 x 292 at (50, 61)): its upper separator is
    /// local rows 88..=89 (screen 149..=150) and its lower border's bright rows start at local
    /// row 280 (screen 341; the double line is 341..=345). The seat rows fill [151, 341).
    #[test]
    fn the_stage_frame_lines_are_the_art_line_positions() {
        let Some((mut loader, _)) = setup() else {
            return;
        };
        let skin = Skin::load(&mut loader, "ui_bgr_multiplayer_stage_border").expect("stage art");
        let (w, h) = skin.size();
        assert_eq!((w, h), (902, 292), "the stage frame art's own size");
        assert_eq!(STAGE_FRAME_AT, (50, 61), "where build_stage draws the art");
        let mut s = Surface::new(w, h).expect("surface");
        s.fill([0, 0, 0, 0]);
        skin.draw(&mut s, 0, 0);
        let bright_full = |y: u32| -> bool {
            let mut opaque = 0u32;
            let mut sum = 0u32;
            for x in 0..w {
                if let Some(p) = s.pixel(x, y) {
                    if p[3] > 0 {
                        opaque += 1;
                        sum += u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
                    }
                }
            }
            opaque * 10 >= w * 9 && sum / (opaque.max(1) * 3) >= 60
        };
        let upper: Vec<u32> = (70..110).filter(|y| bright_full(*y)).collect();
        assert_eq!(upper, vec![88, 89], "the art's upper separator rows");
        let lower: Vec<u32> = (270..292).filter(|y| bright_full(*y)).collect();
        assert_eq!(
            lower,
            vec![280, 281, 283, 284],
            "the art's lower border rows"
        );
        assert_eq!(
            STAGE_FRAME_AT.1 + i32::try_from(*upper.last().expect("upper line")).unwrap() + 1,
            STAGE_SEATS_TOP,
            "the grid starts directly below the upper line"
        );
        assert_eq!(
            STAGE_FRAME_AT.1 + i32::try_from(lower[0]).unwrap(),
            STAGE_SEATS_BOTTOM,
            "the grid ends before the lower border's first bright row"
        );
    }

    fn seats_map(n: usize) -> MapEntry {
        let mut map = maps().into_iter().next().expect("a test map");
        map.stem = format!("Seats_{n}");
        map.title = title_of_stem(&map.stem);
        map.versus_size = None;
        map.coop = false;
        map.race_starts = true;
        map.teams = Default::default();
        map.seats = (0..n)
            .map(|s| SeatInfo {
                label: format!("Humans {}", s + 1),
                race: 1,
                cell: (10 + s as u16, 20),
                one_race: true,
                team: 0,
            })
            .collect();
        map
    }

    fn seats_panel(loader: &mut AssetLoader, strings: &UiStrings, n: usize) -> FreeGamePanel {
        let mut p = FreeGamePanel::new(
            loader,
            strings,
            crate::AddOns {
                addon1: true,
                addon2: true,
            },
            vec![seats_map(n)],
            (1..=10).map(|i| format!("PDM_{i:02}")).collect(),
        )
        .expect("panel");
        p.select_map(0);
        assert_eq!(p.act(FreeGameAction::Accept), None);
        assert!(p.is_stage());
        p.set_race_choices(race_list());
        p
    }

    fn seats_lobby(n: usize) -> LobbyView {
        LobbyView {
            hosting: true,
            me: 1,
            names: vec![String::new(); n],
            ready: vec![false; n],
            teams: vec![0; n],
            team_limit: 2,
            player_limit: 2,
            chat: Vec::new(),
            waiting: None,
            map_stem: Some(format!("Seats_{n}")),
            kinds: (0..n)
                .map(|i| match i {
                    0 => 0,
                    i if i % 2 == 0 => 1,
                    _ => 2,
                })
                .collect(),
            levels: vec![1; n],
            races: vec![0; n],
            code: None,
            ready_me: false,
            ..lobby(true, 0)
        }
    }

    fn seats_slots(n: usize) -> Vec<SlotKind> {
        (0..n)
            .map(|i| match i {
                0 => SlotKind::Human,
                i if i % 2 == 0 => SlotKind::Computer,
                _ => SlotKind::Closed,
            })
            .collect()
    }

    fn check_stage_rows(p: &mut FreeGamePanel, n: usize, what: &str) {
        let x_left = STAGE_FRAME_AT.0;
        let x_right = x_left + 902;
        let combos = p.interactive();
        let mut screen = p.legacy_screen();
        let mut seen = vec![false; n];
        for (which, combo, _, name) in &combos {
            let seat = match which {
                Combo::Startpoint => p.human_seat(),
                Combo::Seat(i)
                | Combo::Team(i)
                | Combo::Level(i)
                | Combo::Race(i)
                | Combo::SeatStart(i) => Some(*i),
                _ => None,
            };
            let Some(seat) = seat else { continue };
            let r = combo.rect();
            assert_eq!(r.y, seat_top(seat, n), "{what} n={n} {which:?}: row top");
            assert_eq!(r.h, seat_box_h(n), "{what} n={n} {which:?}: row height");
            assert!(
                r.x >= x_left && r.x + r.w as i32 <= x_right,
                "{what} n={n} {which:?}: x {}..{} outside the frame",
                r.x,
                r.x + r.w as i32
            );
            assert!(
                r.y >= STAGE_SEATS_TOP && r.y + r.h as i32 <= STAGE_SEATS_BOTTOM,
                "{what} n={n} {which:?}: y {}..{} outside the frame's strip {}..{STAGE_SEATS_BOTTOM}",
                r.y,
                r.y + r.h as i32,
                STAGE_SEATS_TOP
            );
            // The clickable widget and the drawn border are the same rectangle.
            let hit = p
                .tree()
                .find(name)
                .unwrap_or_else(|| panic!("{what} n={n}: no button {name}"));
            assert_eq!(
                p.tree()
                    .find(&format!("img{name}"))
                    .expect("drawn border")
                    .canvas_rect(),
                r,
                "{what} n={n} {name}: drawn border"
            );
            assert_eq!(hit.canvas_rect(), r, "{what} n={n} {name}: hit rectangle");
            let arrow = p
                .tree()
                .find(&format!("arrow{name}"))
                .expect("arrow")
                .canvas_rect();
            assert!(
                arrow.x >= r.x
                    && arrow.x + arrow.w as i32 <= r.x + r.w as i32
                    && arrow.y >= r.y
                    && arrow.y + arrow.h as i32 <= r.y + r.h as i32,
                "{what} n={n} {name}: arrow {arrow:?} outside box {r:?}"
            );
            let lbl = p
                .tree()
                .find(&format!("lb{name}"))
                .expect("box label")
                .canvas_rect();
            assert!(
                lbl.x >= r.x
                    && lbl.x + lbl.w as i32 <= r.x + r.w as i32
                    && lbl.y >= r.y
                    && lbl.y + lbl.h as i32 <= r.y + r.h as i32,
                "{what} n={n} {name}: label {lbl:?} outside box {r:?}"
            );
            let top = lbl.y - r.y;
            let bottom = r.y + r.h as i32 - (lbl.y + lbl.h as i32);
            assert!(
                (top - bottom).abs() <= 1,
                "{what} n={n} {name}: label not centred ({top} above, {bottom} below)"
            );
            assert_eq!(
                screen.click(r.x + r.w as i32 / 2, r.y + r.h as i32 / 2),
                Some(FreeGameAction::Box(*which)),
                "{what} n={n} {name}: a click inside the box"
            );
            seen[seat] = true;
        }
        assert!(
            seen.iter().all(|s| *s),
            "{what} n={n}: every seat has a row control ({seen:?})"
        );
        let h = seat_box_h(n) as i32;
        for i in 0..n {
            let top = seat_top(i, n);
            if i + 1 < n {
                assert!(
                    top + h <= seat_top(i + 1, n),
                    "{what} n={n}: rows {i} and {} overlap ({}..{} and {})",
                    i + 1,
                    top,
                    top + h,
                    seat_top(i + 1, n)
                );
            }
            let row = p
                .tree()
                .find(&format!("lbRow{i}"))
                .expect("row label")
                .canvas_rect();
            assert!(
                row.y >= top && row.y + row.h as i32 <= top + h,
                "{what} n={n}: row label {i} {row:?} outside its row {top}..{}",
                top + h
            );
            let top_margin = row.y - top;
            let bottom_margin = top + h - (row.y + row.h as i32);
            assert!(
                (top_margin - bottom_margin).abs() <= 1,
                "{what} n={n}: row label {i} not centred ({top_margin} above, {bottom_margin} below)"
            );
            if let Some(team) = p.tree().find(&format!("lbTeam{i}")) {
                let r = team.canvas_rect();
                assert!(
                    r.y >= top && r.y + r.h as i32 <= top + h,
                    "{what} n={n}: dash/team label {i} {r:?} outside its row"
                );
                let above = r.y - top;
                let below = top + h - (r.y + r.h as i32);
                assert!(
                    (above - below).abs() <= 1,
                    "{what} n={n}: dash/team label {i} not centred ({above} above, {below} below)"
                );
            }
            if n <= 5 {
                // The r42 layout for 2..=5 seats: 180 + 31 i, 29-px boxes, labels at top + 7
                // (baseline top + 20), arrow at top + 3. Unchanged, so those pages are pixel-equal.
                assert_eq!(top, 180 + 31 * i as i32);
                assert_eq!(seat_box_h(n), ENTRY_H);
                assert_eq!(seat_base(i, n), 180 + 31 * i as i32 + 20);
                assert_eq!(row.y, 180 + 31 * i as i32 + 7);
            }
        }
    }

    /// MAP-01-15 (versus226 follow-up): every seat row stays between the real frame lines for
    /// 2..=8 seats on both the free game and the LAN lobby stage: inside the frame, no overlap,
    /// hit rectangle = drawn rectangle, centred labels and arrow; 2..=5 seats are the unchanged
    /// r42 layout (so those pages stay pixel-equal); 6..=8 start below the upper line with a
    /// nearest-equal pitch and a lower box where the pitch needs it.
    #[test]
    fn the_stage_rows_fit_between_the_frame_lines_for_two_to_eight_seats() {
        for n in 2..=8usize {
            let h = seat_box_h(n) as i32;
            assert!(h >= 16, "n={n}: row box {h} cannot hold the 16-px text");
            assert!(h <= ENTRY_H as i32);
            for i in 0..n {
                let top = seat_top(i, n);
                assert!(
                    top >= STAGE_SEATS_TOP,
                    "n={n}: row {i} top {top} above the strip"
                );
                assert!(
                    top + h <= STAGE_SEATS_BOTTOM,
                    "n={n}: row {i} bottom {} below the strip (line {STAGE_SEATS_BOTTOM})",
                    top + h
                );
                if i + 1 < n {
                    assert!(
                        top + h <= seat_top(i + 1, n),
                        "n={n}: rows {i} and {} overlap",
                        i + 1
                    );
                }
            }
        }
        assert_eq!((seat_pitch(6), seat_box_h(6)), (32, 29));
        assert_eq!((seat_pitch(7), seat_box_h(7)), (27, 26));
        assert_eq!((seat_pitch(8), seat_box_h(8)), (24, 22));
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        for n in 2..=8usize {
            let mut free = seats_panel(&mut loader, &strings, n);
            free.set_slots(seats_slots(n));
            check_stage_rows(&mut free, n, "free game");
            let mut lan = seats_panel(&mut loader, &strings, n);
            lan.set_lobby(seats_lobby(n));
            lan.set_slots(seats_slots(n));
            check_stage_rows(&mut lan, n, "LAN lobby");
        }
    }

    /// MAP-01-15 (versus226 follow-up): with 8 seats an opened seat (Status) list keeps its
    /// normal 29-px entries, draws above the rows below it and takes their clicks.
    #[test]
    fn an_open_eight_seat_status_list_lies_above_the_rows_below() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let n = 8;
        let mut p = seats_panel(&mut loader, &strings, n);
        p.set_lobby(seats_lobby(n));
        p.set_slots(seats_slots(n));
        assert_eq!(p.act(FreeGameAction::Box(Combo::Seat(6))), None);
        assert_eq!(p.open_combo(), Some(Combo::Seat(6)));
        let combos = p.interactive();
        let (_, open, _, _) = combos
            .iter()
            .find(|(which, ..)| *which == Combo::Seat(6))
            .expect("row 7's status list");
        assert!(open.is_open());
        let r6 = open.rect();
        let entry = open.entry_rect(0);
        assert_eq!(entry.h, ENTRY_H, "the opened list keeps its normal entries");
        assert_eq!(entry.y, r6.y + r6.h as i32, "the list opens below the box");
        let r7 = seat_rect(SEAT_BOX_X, 7, n, 149);
        assert!(
            entry.x == r7.x && entry.y < r7.y + r7.h as i32 && entry.y + entry.h as i32 > r7.y,
            "entry {entry:?} must overlap row 8's box {r7:?}"
        );
        let x = r7.x + 10;
        let y = r7.y + 5;
        assert!(x >= entry.x && x < entry.x + entry.w as i32);
        assert!(y >= entry.y && y < entry.y + entry.h as i32);
        let hit = p.tree().hit(x, y).expect("something under the pointer");
        assert_eq!(
            p.tree().node(hit).and_then(|node| node.action()),
            Some(&FreeGameAction::Pick(Combo::Seat(6), 0)),
            "the open list takes the click from row 8's status box"
        );
        let mut screen = p.legacy_screen();
        assert_eq!(
            screen.click(x, y),
            Some(FreeGameAction::Pick(Combo::Seat(6), 0))
        );
        // The list is drawn after the rows (the tree's order is the draw order): its entry's
        // node stands later than row 8's status box.
        let order = p.tree().order();
        let pos = |name: &str| -> Option<usize> {
            let id = p.tree().id(name)?;
            order.iter().position(|n| *n == id)
        };
        assert!(
            pos("cbSeat6Item0") > pos("cbSeat7"),
            "row 7's open entry follows row 8's box in draw order"
        );
    }

    /// The six shipped races and one mod race, as the app hands them (FACTION-02-4).
    fn race_list() -> Vec<(u8, String)> {
        [
            "Humans",
            "Dwarves",
            "Elves",
            "Trolls",
            "Orcs",
            "Dark Elves",
            "Undead",
        ]
        .iter()
        .zip(1u8..)
        .map(|(name, race)| (race, (*name).to_string()))
        .collect()
    }

    /// FACTION-02-4: the Race column shows only while a mod race is offered; a seat starts on its
    /// own race, a pick changes it, the race goes with the human when it moves seats, and the
    /// setup hands every seat's race over. A race the list does not hold is refused.
    #[test]
    fn the_race_column_chooses_each_seats_race() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.select_map(8);
        p.act(FreeGameAction::Accept);
        p.set_race_choices(race_list()[..6].to_vec());
        assert!(!p.races_offered(), "shipped races only: no column");
        assert!(!p
            .interactive()
            .iter()
            .any(|(c, ..)| matches!(c, Combo::Race(_))));
        p.set_race_choices(race_list());
        assert!(p.races_offered());
        p.toggle_slot(1);
        let boxes: Vec<Combo> = p
            .interactive()
            .iter()
            .map(|(c, ..)| *c)
            .filter(|c| matches!(c, Combo::Race(_)))
            .collect();
        assert_eq!(
            boxes,
            vec![Combo::Race(0), Combo::Race(1)],
            "human and computer"
        );
        assert_eq!(p.seat_race(0), 1, "the seat's own race first");
        p.act(FreeGameAction::Box(Combo::Race(0)));
        assert_eq!(p.act(FreeGameAction::Pick(Combo::Race(0), 6)), None);
        assert_eq!(p.seat_race(0), 7);
        assert!(!p.set_seat_race(1, 9), "not in the list");
        assert!(p.set_seat_race(1, 7));
        let setup = p.setup().unwrap();
        assert_eq!(&setup.races[..2], &[7, 7]);
        // The human moves to seat 2: its race goes with it, the seat left keeps none chosen.
        p.set_human_seat(2);
        assert_eq!(p.seat_race(2), 7);
        // A lobby's host picks through the lobby.
        p.set_lobby(lobby(true, 0));
        assert_eq!(
            p.act(FreeGameAction::Pick(Combo::Race(2), 3)),
            Some(FreeGameEvent::SeatRace { seat: 2, race: 4 })
        );
        // Every player picks its own seat's race: the host leaves a joined player's alone (it
        // sets its own and the computer's), the joiner has its own only.
        let race_boxes = |p: &FreeGamePanel| -> Vec<Combo> {
            p.interactive()
                .iter()
                .map(|(c, ..)| *c)
                .filter(|c| matches!(c, Combo::Race(_)))
                .collect()
        };
        p.slots[0] = SlotKind::Human;
        p.slots[1] = SlotKind::Remote { player: 2 };
        p.slots[2] = SlotKind::Computer;
        p.set_lobby(lobby(true, 0));
        assert_eq!(race_boxes(&p), vec![Combo::Race(0), Combo::Race(2)]);
        p.slots[0] = SlotKind::Remote { player: 1 };
        p.slots[1] = SlotKind::Human;
        p.set_lobby(lobby(false, 0));
        assert_eq!(race_boxes(&p), vec![Combo::Race(1)]);
    }

    /// FACTION-02-4: a map whose starts have no race monument (the RPG maps) offers no Race column;
    /// every seat plays its own race there, and a preset is refused.
    #[test]
    fn a_map_without_race_monuments_has_no_race_column() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.set_race_choices(race_list());
        p.act(FreeGameAction::Accept);
        for (map, offered) in [(8, true), (5, false), (8, true)] {
            p.select_map(map);
            assert_eq!(p.races_offered(), offered, "map {map}");
            let boxes = p.interactive();
            let shown = boxes.iter().any(|(c, ..)| matches!(c, Combo::Race(_)));
            assert_eq!(shown, offered, "map {map}");
            assert_eq!(p.set_seat_race(0, 7), offered, "map {map}");
            assert_eq!(p.seat_race(0), if offered { 7 } else { 1 }, "map {map}");
        }
    }

    /// FACTION-02-6: in a lobby each player picks its own start (the host the computers' too), a
    /// start another player holds is refused, and every row names its start - as a box or a label.
    #[test]
    fn a_lobby_row_names_its_start_and_a_player_picks_its_own() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.select_map(1);
        p.act(FreeGameAction::Accept);
        let labels: Vec<String> = p.maps()[1].seats.iter().map(|s| s.label.clone()).collect();
        let boxes = |p: &FreeGamePanel| -> Vec<(usize, String)> {
            p.interactive()
                .iter()
                .filter_map(|(c, b, ..)| match c {
                    Combo::SeatStart(i) => Some((*i, b.selected_text().to_string())),
                    _ => None,
                })
                .collect()
        };
        let mut check = |hosting: bool, slots: Vec<SlotKind>, own: &[usize]| {
            p.set_lobby(lobby(hosting, 0));
            p.set_slots(slots);
            let boxes = boxes(&p);
            assert_eq!(boxes.iter().map(|b| b.0).collect::<Vec<_>>(), own);
            for (i, label) in labels.iter().enumerate() {
                let shown = boxes.iter().find(|b| b.0 == i).map(|b| b.1.clone());
                let name = format!("lbSeat{i}");
                let text = p
                    .tree()
                    .find(&name)
                    .and_then(|n| n.text().map(str::to_string));
                assert_eq!(shown.is_some(), text.is_none(), "row {i}: one of the two");
                assert_eq!(shown.or(text).as_ref(), Some(label), "row {i}");
            }
            let mine = own[0];
            for to in 0..labels.len() {
                let free = to != mine && !matches!(p.slots()[to], SlotKind::Remote { .. });
                let want = free.then_some(FreeGameEvent::SeatStart { seat: mine, to });
                assert_eq!(
                    p.act(FreeGameAction::Pick(Combo::SeatStart(mine), to)),
                    want
                );
            }
        };
        let (me, computer) = (SlotKind::Human, SlotKind::Computer);
        check(
            true,
            vec![me, SlotKind::Remote { player: 2 }, computer],
            &[0, 2],
        );
        check(
            false,
            vec![SlotKind::Remote { player: 1 }, me, computer],
            &[1],
        );
        check(
            false,
            vec![SlotKind::Closed, SlotKind::Remote { player: 1 }, me],
            &[2],
        );
    }

    /// The screen opened again (back from the creation screen) keeps the seats and their races.
    #[test]
    fn a_reopened_screen_keeps_the_chosen_races() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.select_map(8);
        p.set_race_choices(race_list());
        p.toggle_slot(1);
        assert!(p.set_seat_race(0, 7) && p.set_seat_race(1, 4));
        let mut again = panel(&mut loader, &strings, true);
        again.set_race_choices(race_list());
        again.restore(&p.choices());
        assert_eq!((again.seat_race(0), again.seat_race(1)), (7, 4));
        assert_eq!(again.slots, p.slots);
    }

    /// MAP-01-15 (lane versus226): a versus map's stage rows are the section of the lobby's team
    /// limit (The_Pit's shape: 2 teams of 4 starts, then 4 teams of 2), each row carrying its
    /// start's team. The single game shows the map's own list (the 2-team section) with its Team
    /// column; a lobby of 4 teams switches to the 4-team section; leaving the lobby returns to
    /// the map's own list.
    #[test]
    fn a_versus_maps_stage_rows_follow_the_lobby_team_limit() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        let seat = |i: u16, team: u8| SeatInfo {
            label: format!("Start {i}"),
            race: 1 + (i % 6) as u8,
            cell: (10 * i, 20),
            one_race: true,
            team,
        };
        let two: Vec<Vec<SeatInfo>> = vec![
            (0..4).map(|i| seat(i, 1)).collect(),
            (4..8).map(|i| seat(i, 2)).collect(),
        ];
        let four: Vec<Vec<SeatInfo>> = (0..4)
            .map(|t| (0..2).map(|k| seat(t * 2 + k, 1 + t as u8)).collect())
            .collect();
        let flat = |s: &[Vec<SeatInfo>]| -> Vec<SeatInfo> { s.iter().flatten().cloned().collect() };
        let map = &mut p.maps[7];
        map.stem = "lan/The_Pit".into();
        map.seats = flat(&two);
        map.teams = [two.clone(), Vec::new(), four.clone()];
        let synthetic = map.clone();
        p.all_maps[7] = synthetic;
        assert_eq!(map.team_limits(), vec![2, 4]);
        assert_eq!(map.lobby_team_limit(2), 2);
        assert_eq!(
            map.lobby_team_limit(3),
            4,
            "no 3-team section: the nearest is 4"
        );
        assert!(map.seats_for(3).is_none());
        p.select_map(7);
        let teams =
            |p: &FreeGamePanel| -> Vec<u8> { p.stage_seats().iter().map(|s| s.team).collect() };
        assert_eq!(
            teams(&p),
            [1, 1, 1, 1, 2, 2, 2, 2],
            "the map's own list: 2 teams of 4 starts"
        );
        assert_eq!(p.slots.len(), 8);
        // The single game shows the Team column of each row's start.
        p.act(FreeGameAction::Accept);
        let team_of = |p: &FreeGamePanel, name: &str| -> Option<String> {
            p.screen().widgets().iter().find_map(|w| match w {
                Widget::Label(l) if l.name == name => Some(l.text.clone()),
                _ => None,
            })
        };
        assert!(
            team_of(&p, "lbTeam4").is_some_and(|t| t.contains('2')),
            "seat 4 is in team 2"
        );
        p.act(FreeGameAction::Cancel);
        // A lobby of 4 teams: the 4-team section's starts, teams 1..=4.
        let mut view = lobby(true, 0);
        view.map_stem = Some("lan/The_Pit".into());
        view.team_limit = 4;
        view.teams = (1..=4).flat_map(|t| [t, t]).collect();
        view.kinds = vec![0, 0, 1, 2, 0, 0, 0, 0];
        view.names = vec![String::new(); 8];
        view.ready = vec![false; 8];
        view.levels = vec![1; 8];
        p.set_lobby(view);
        assert_eq!(teams(&p), [1, 1, 2, 2, 3, 3, 4, 4]);
        p.clear_lobby();
        assert_eq!(teams(&p), [1, 1, 1, 1, 2, 2, 2, 2]);
    }

    /// MAP-01-15 / `0x0099D3E0` (lane versus226): the host page's limits filter the map list.
    /// At the defaults (player limit 2, team limit 2) the free game map with one start
    /// (Questplace's shape) and the 0-start map are hidden, the free map with three starts and
    /// the versus maps whose team-limit section has at least two starts are listed. Raising the
    /// player limit hides maps whose section (or free-game list) seats fewer; raising the team
    /// limit hides a versus map that has no section for it (The_Pit has 2 and 4 teams, no 3),
    /// and when the selected map is hidden no row is selected (the host page has no map).
    #[test]
    fn the_host_page_limits_filter_the_map_list_like_the_original() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        let _ = p.act(FreeGameAction::Pick(Combo::Network, 1));
        assert_eq!(p.net_mode(), NetMode::Lan);
        let seat = |i: u16, team: u8| SeatInfo {
            label: format!("Start {i}"),
            race: 1 + (i % 6) as u8,
            cell: (10 * i, 20),
            one_race: true,
            team,
        };
        let floor = |stem: &str, n: usize| MapEntry {
            stem: stem.into(),
            title: stem.into(),
            side: 64,
            faction: String::new(),
            level_range: String::new(),
            versus_size: None,
            seats: (0..n).map(|i| seat(i as u16, 0)).collect(),
            preview: None,
            coop: false,
            race_starts: false,
            teams: Default::default(),
        };
        let flat = |s: &[Vec<SeatInfo>]| -> Vec<SeatInfo> { s.iter().flatten().cloned().collect() };
        let free3 = floor("Free3", 3);
        let free1 = floor("Free1", 1);
        let free0 = floor("Free0", 0);
        // The_Pit: 2 teams of 4 starts, no 3-team section, 4 teams of 2.
        let two: Vec<Vec<SeatInfo>> = vec![
            (0..4).map(|i| seat(i, 1)).collect(),
            (4..8).map(|i| seat(i, 2)).collect(),
        ];
        let four: Vec<Vec<SeatInfo>> = (0..4)
            .map(|t| (0..2).map(|k| seat(t * 2 + k, 1 + t as u8)).collect())
            .collect();
        let mut pit = floor("Pit", 8);
        pit.seats = flat(&two);
        pit.teams = [two.clone(), Vec::new(), four.clone()];
        // Fallfire's shape: 2 teams of 1, 3 teams of 1.
        let mut fire = floor("Fire", 2);
        let fire2: Vec<Vec<SeatInfo>> = vec![vec![seat(0, 1)], vec![seat(1, 2)]];
        let fire3: Vec<Vec<SeatInfo>> = vec![vec![seat(0, 1)], vec![seat(1, 2)], vec![seat(2, 3)]];
        fire.seats = flat(&fire2);
        fire.teams = [fire2, fire3, Vec::new()];
        p.set_maps(vec![
            free3.clone(),
            free1.clone(),
            free0.clone(),
            pit.clone(),
            fire.clone(),
        ]);
        let stems = |p: &FreeGamePanel| -> Vec<String> {
            p.maps().iter().map(|m| m.stem.clone()).collect()
        };
        assert_eq!(
            stems(&p),
            ["Free3", "Pit", "Fire"],
            "defaults: player limit 2, team limit 2; the 1- and 0-start free maps are hidden"
        );
        // Raising the player limit narrows the list to maps whose section seats that many.
        let set_player = |p: &mut FreeGamePanel, n: usize| {
            let _ = p.act(FreeGameAction::Pick(Combo::PlayerLimit, n));
        };
        set_player(&mut p, 2); // player limit 4
        assert_eq!(p.player_limit(), 4);
        assert_eq!(stems(&p), ["Pit"], "only the 8-start section seats 4");
        // Back to 2, then the 3-team limit: The_Pit has no 3-team section, Fallfire does.
        set_player(&mut p, 0);
        let _ = p.act(FreeGameAction::Pick(Combo::TeamLimit, 1));
        assert_eq!(p.team_limit(), 3);
        assert_eq!(stems(&p), ["Free3", "Fire"]);
        // Selecting The_Pit at 2 teams and then 3 teams: it is filtered out and no row stays
        // selected (the host page has no map until another is picked).
        let _ = p.act(FreeGameAction::Pick(Combo::TeamLimit, 0));
        assert!(p.select_stem("Pit"));
        assert!(p.setup().is_some());
        let _ = p.act(FreeGameAction::Pick(Combo::TeamLimit, 1));
        assert_eq!(stems(&p), ["Free3", "Fire"]);
        assert!(p.setup().is_none(), "the hidden map left no selection");
        assert_eq!(p.selected(), p.maps().len());
    }

    fn lobby(hosting: bool, chat: usize) -> LobbyView {
        LobbyView {
            hosting,
            me: if hosting { 1 } else { 2 },
            names: vec!["Mic".into(), "Ann".into(), String::new()],
            ready: vec![true, !hosting, false],
            teams: vec![1, 2, 0],
            team_limit: 2,
            player_limit: 2,
            net: NetBox {
                code_label: netbox::JOIN_CODE.into(),
                addresses: vec!["192.0.2.1:25000".into()],
                warning: Some(netbox::REFUSED.into()),
                details: vec![netbox::FRITZ_HINT.into()],
                ..NetBox::default()
            },
            chat: (0..chat)
                .map(|i| format!("Ann: line {i} of the chat"))
                .collect(),
            waiting: Some("waiting for Ann".into()),
            map_stem: Some("Test_Map_01".into()),
            kinds: vec![0, 0, 1],
            levels: vec![1, 1, 2],
            races: Vec::new(),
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
            "3 game(s) found: click one, then Join. The firewall may ask once, and a longer line \
             than the page holds goes on to a second page behind the More mark."
                .repeat(3),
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
        // The Race column (FACTION-02-4): a faction mod adds race 7; a computer seat's list open.
        let mut p = panel(loader, strings, true);
        p.select_map(8);
        p.act(FreeGameAction::Accept);
        p.toggle_slot(1);
        p.set_race_choices(race_list());
        p.act(FreeGameAction::Box(Combo::Race(1)));
        out.push(("stage, race column, a race list open".to_string(), p));
        let mut p = panel(loader, strings, true);
        p.select_map(1);
        p.act(FreeGameAction::Accept);
        p.set_race_choices(race_list());
        p.set_lobby(LobbyView {
            races: vec![7, 2, 7],
            ..lobby(true, 2)
        });
        p.set_slots(vec![
            SlotKind::Human,
            SlotKind::Remote { player: 2 },
            SlotKind::Computer,
        ]);
        out.push(("stage, host lobby with races".to_string(), p));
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
    fn a_game_by_a_listed_name_is_refused_with_the_games_text() {
        // 0x00994C60 cases 5 and 6: the whole name, upper and lower case told apart.
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        assert!(!p.refuse_duplicate_name("Game 1"), "an empty list");
        p.set_found(found());
        for free in ["game 1", "Game", "Game 10"] {
            assert!(!p.refuse_duplicate_name(free), "{free}");
        }
        assert_eq!(p.net_notice(), None);
        assert!(p.refuse_duplicate_name("Game 1"));
        assert_eq!(p.net_notice(), Some(strings.get(0x1B78).as_str()));
    }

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
            assert_eq!(&text(&p, &format!("btHead_LANClient{i}")), head);
        }
        // Row 0: name, map with its difficulty text, players, ping, status, no lock.
        assert_eq!(text(&p, "lbBrowser0_0"), "Game 0");
        assert_eq!(
            text(&p, "lbBrowser1_0"),
            format!("Test_Map_00 - {}", p.texts.levels[0])
        );
        assert_eq!(text(&p, "lbBrowser2_0"), "1/3");
        assert_eq!(text(&p, "lbBrowser3_0"), "4");
        assert_eq!(text(&p, "lbBrowser4_0"), STATUS_GLYPH);
        assert_eq!(text(&p, "lbBrowser5_0"), "");
        // Row 1 has a password: the lock glyph's cell is not empty.
        assert_eq!(text(&p, "lbBrowser5_1"), p.texts.lock);
        // Row 2 speaks another version: marked by the glyph's colour, not joined.
        let mark = |p: &FreeGamePanel, row: usize| {
            let name = format!("lbBrowser4_{row}");
            p.flat.widgets().iter().find_map(|w| match w {
                Widget::Label(l) if l.name == name => Some(l.colour),
                _ => None,
            })
        };
        assert_eq!(mark(&p, 0), Some(STATUS_GOOD));
        assert_eq!(mark(&p, 2), Some(STATUS_BAD));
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

    /// UI-01-292: the list stands in the order of the games' names whatever the search's order and
    /// their case, the pick stays with its game over a new search, and a list longer than the page
    /// has a scroll bar: arrows and groove one row, the wheel as many as it says, the thumb drags.
    #[test]
    fn the_browser_orders_by_name_keeps_the_pick_and_scrolls() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let game = |n: usize| FoundGame {
            name: format!(
                "{} {n:02}",
                if n.is_multiple_of(2) { "game" } else { "GAME" }
            ),
            compatible: true,
            addr: format!("10.0.0.{n}:1"),
            ..FoundGame::default()
        };
        let mut p = panel(&mut loader, &strings, true);
        p.act(FreeGameAction::Pick(Combo::Network, 1));
        p.set_found((0..5).rev().map(game).collect());
        p.act(FreeGameAction::Browse);
        let names = |p: &FreeGamePanel| -> Vec<String> {
            p.found().iter().map(|g| g.name.to_lowercase()).collect()
        };
        assert_eq!(names(&p)[0], "game 00");
        assert!(names(&p).is_sorted());
        assert!(p.tree().find("sbLANClient").is_none(), "five rows fit");
        p.act(FreeGameAction::PickGame(1));
        p.set_found((0..30).rev().map(game).collect());
        assert_eq!(p.picked(), Some(1), "the pick is still game 01");
        p.set_found((1..30).map(game).collect());
        assert_eq!(p.picked(), Some(0), "one row up, the same game");
        p.set_found((2..32).map(game).collect());
        assert_eq!(p.picked(), None, "its game is gone");
        assert!(p.tree().find("sbLANClient").is_some());
        let page = p.browser_rows();
        let (x, y) = (BROWSER_BAR.0 + 15, BROWSER_BAR.1);
        p.pointer_down(x, y + 330);
        p.pointer_up(x, y + 330);
        assert_eq!(p.browse_first(), 1, "the down arrow");
        p.pointer_down(x, y + 310);
        p.pointer_up(x, y + 310);
        assert_eq!(p.browse_first(), 2, "the groove steps a row in a grid");
        p.wheel(3);
        assert_eq!(p.browse_first(), 5);
        p.wheel(-99);
        assert_eq!(p.browse_first(), 0);
        p.pointer_down(x, y + 50);
        p.pointer_move(x, y + 400);
        assert_eq!(p.browse_first(), 30 - page, "dragged to the end");
        assert_eq!(p.pointer_up(x, y + 400), None);
        // The rows name the games they show.
        p.pointer_down(100, BROWSER_TOP + 5);
        p.pointer_up(100, BROWSER_TOP + 5);
        assert_eq!(p.picked(), Some(30 - page));
        // The keys keep the pick in the page.
        p.step_selection(-1);
        assert_eq!(p.browse_first(), 29 - page);
    }

    /// UI-01-66 (`0x009D5020`, `0x009D4BA0`): a free game map's info is its name and "Race, level
    /// area", a versus map's its name and the most players and teams; labels gold, values grey, an
    /// empty line between two blocks.
    #[test]
    fn the_map_info_is_the_originals_labelled_block() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        let label = |id: u16| (format!("{}:", strings.get(id)), GOLD);
        let value = |text: &str| (text.to_string(), GREY);
        let gap = || (String::new(), GREY);
        let title = p.maps()[1].title.clone();
        assert_eq!(
            p.info_rows(&p.maps()[1]),
            [
                label(0x19C4),
                value(&title),
                gap(),
                label(0x1BFB),
                value("Dark Side, 3 - 7"),
            ]
        );
        let title = p.maps()[7].title.clone();
        assert_eq!(
            p.info_rows(&p.maps()[7]),
            [
                label(0x19C4),
                value(&title),
                gap(),
                label(0x19C5),
                value("4"),
                gap(),
                label(0x19D2),
                value("2"),
            ]
        );
        // The page draws the chosen map's lines, the empty one as a gap.
        p.select_map(1);
        let drawn = |name: &str| {
            p.tree()
                .find(name)
                .and_then(|n| n.text().map(str::to_string))
        };
        assert_eq!(drawn("lbMapInfo_LANHost0"), Some(label(0x19C4).0));
        assert_eq!(drawn("lbMapInfo_LANHost2"), None);
        assert_eq!(
            drawn("lbMapInfo_LANHost4").as_deref(),
            Some("Dark Side, 3 - 7")
        );
        // A name of two lines leaves no room for the gaps: every line is still there.
        let mut long = p.maps()[7].clone();
        long.title = "a mod with a long name: The valley of the forgotten kings".to_string();
        let rows = p.info_rows(&long);
        assert_eq!(rows.len(), 7);
        assert!(rows.iter().all(|(line, _)| !line.is_empty()));
    }

    /// The map info, the stage's summary and our own captions fit their places in the languages of
    /// the base font sheets (Russian and Polish have their own sheets and code pages), at 720 and
    /// 1080 lines. The browser's note keeps to its two lines in every language.
    #[test]
    fn the_pages_texts_fit_in_every_language() {
        let Some((mut loader, _)) = setup() else {
            return;
        };
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            return;
        };
        let path = std::path::Path::new(&install)
            .join("data")
            .join("GameData.cff");
        let Ok(db) = sf_data::Database::load(&path) else {
            return;
        };
        let own = |text: &str, language: u8| crate::own_text::tr_in(text, language);
        for language in 0..7 {
            let note = wrap(&own(BROWSE_NOTE, language), 96);
            assert!(note.len() <= 2, "language {language}: {note:?}");
        }
        for language in 0..=4 {
            let strings = UiStrings::from_database(&db, language);
            let mut p = panel(&mut loader, &strings, true);
            for (w, h) in [(1280, 720), (1920, 1080)] {
                let fonts = FontSet::load_in(&mut loader, h, &[LABEL_FONT, BUTTON_FONT], language)
                    .expect("the base sheets");
                let scale = crate::skin::UiScale::filling(w, h);
                for map in [1, 7] {
                    p.select_map(map);
                    for stage in [false, true] {
                        if stage {
                            p.act(FreeGameAction::Accept);
                        }
                        let mut cut = p.screen().overflowing(&fonts, scale);
                        cut.retain(|o| {
                            ["lbMapInfo", "lbSummary", "lbSubHeader"]
                                .iter()
                                .any(|name| o.name.starts_with(name))
                        });
                        assert!(cut.is_empty(), "language {language}, {w}x{h}: {cut:?}");
                    }
                    p.act(FreeGameAction::Cancel);
                }
                // Our own captions: (text, room in canvas pixels, font).
                let boxed = 149 - crate::combo::TEXT_RESERVE as i32;
                let button = 154 - 2 * crate::widget::BUTTON_MARGIN;
                for (text, room, font) in [
                    (SINGLE_GAME, boxed, LABEL_FONT),
                    (COMPUTER, boxed, LABEL_FONT),
                    (CLOSED, boxed, LABEL_FONT),
                    (EXTREME_LABEL, boxed, LABEL_FONT),
                    (NETWORK, 190, LABEL_FONT),
                    (JOIN_AT, 200, LABEL_FONT),
                    (BROWSE_GAMES, button, BUTTON_FONT),
                    (CHANGE_AVATAR, button, BUTTON_FONT),
                    (READY, button, BUTTON_FONT),
                    (NOT_READY, button, BUTTON_FONT),
                ] {
                    let text = own(text, language);
                    let width = fonts.get(font).expect("face").text_width(&text);
                    let room = scale.x(room);
                    assert!(
                        i64::from(width) <= i64::from(room),
                        "language {language}, {w}x{h}: {text} is {width} of {room}"
                    );
                }
            }
        }
    }

    /// UI-01-328 (owner 2026-12-03): the stage's Player and Startpoint columns line up
    /// row by row. The human's start-point drop-down stands in its own row of the Startpoint
    /// column (not in the band under the headers); each row's Player cell says what the seat is -
    /// "Player N" for the human, "Computer" for a computer seat - and a closed seat's cell stays
    /// empty, because its Status box already says "Closed" and the Startpoint column names it.
    #[test]
    fn the_stage_rows_say_what_a_seat_is_and_the_start_point_stands_in_its_row() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let mut p = panel(&mut loader, &strings, true);
        p.select_map(0);
        p.act(FreeGameAction::Accept);
        // A coop map: the human at seat 0, the others closed.
        assert_eq!(p.slots()[0], SlotKind::Human);
        let seats = p.maps()[p.selected()].seats.clone();
        let rows = seats.len();
        // The start point's box sits in the human's row, at the Startpoint column's x.
        let (_, combo, ..) = p
            .interactive()
            .into_iter()
            .find(|(which, ..)| *which == Combo::Startpoint)
            .expect("the start point is a drop-down");
        let rect = combo.rect();
        assert_eq!(rect.x, 501, "the Startpoint column");
        assert_eq!(
            rect.y,
            seat_top(0, rows),
            "the human's own row, not the band under the headers"
        );
        // Every row's Player cell, and every non-human start point, is drawn.
        for (i, seat) in seats.iter().enumerate() {
            let row = p
                .tree()
                .find(&format!("lbRow{i}"))
                .and_then(|n| n.text().map(str::to_string))
                .unwrap_or_default();
            let seat_cell = p
                .tree()
                .find(&format!("lbSeat{i}"))
                .and_then(|n| n.text().map(str::to_string));
            if i == 0 {
                assert_eq!(row, "Player 1", "the human's row names the player");
                assert!(
                    seat_cell.is_none(),
                    "the human's start point is the drop-down itself, not a label over it"
                );
            } else {
                // A closed seat's Player cell is empty: its Status box says "Closed" and the
                // Startpoint column names the seat, and the label would be the same name twice
                // in one row (owner 2026-12-03).
                assert_eq!(row, "", "seat {i} is closed: its Player cell stays empty");
                assert_eq!(
                    seat_cell.as_deref(),
                    Some(seat.label.as_str()),
                    "seat {i}'s start point names its seat"
                );
            }
        }
        // A computer seat keeps its kind word, and its difficulty follows it.
        p.toggle_slot(1);
        assert_eq!(p.slots()[1], SlotKind::Computer);
        let row = p
            .tree()
            .find("lbRow1")
            .and_then(|n| n.text().map(str::to_string))
            .unwrap_or_default();
        assert_eq!(row, "Computer");
    }

    /// MP-01-33: at 1280x720 and 1920x1080, in the real fonts, a hosting player behind
    /// a refusing router sees the join code, the addresses, the refusal and the whole advice on
    /// the first page, and no caption of the reworked screens runs out of its rectangle.
    #[test]
    fn nothing_of_the_network_box_is_cut_at_the_lobbys_sizes() {
        let Some((mut loader, strings)) = setup() else {
            return;
        };
        let code = "JFKAI4TQGAEKKQ7KAGB2QAAAAUAAACQ6".to_string();
        let advice = netbox::MANUAL_FORWARD
            .replace("{port}", "25000")
            .replace("{ip}", "192.168.178.165");
        let mut view = lobby(true, 3);
        view.code = Some(code.clone());
        view.chat = vec!["Ann: the port is open now, try the join code".into(); 3];
        view.net = NetBox {
            code_label: netbox::JOIN_CODE.into(),
            addresses: vec![
                "192.168.178.165:25000".into(),
                "[2001:db8:1234:5678:9abc:def0:1234:5678]:25000".into(),
            ],
            warning: Some(netbox::REFUSED.into()),
            advice: Some(advice.clone()),
            nat: Some(netbox::NAT_SYMMETRIC.into()),
            notes: vec![netbox::SEND_CODE.into(), netbox::HOST_HANGS.into()],
            details: vec![netbox::FRITZ_HINT.into()],
        };
        let mut p = panel(&mut loader, &strings, true);
        p.select_map(1);
        p.act(FreeGameAction::Accept);
        p.set_slots(vec![SlotKind::Human, SlotKind::Closed, SlotKind::Computer]);
        p.set_lobby(view);
        let mut online = panel(&mut loader, &strings, true);
        online.act(FreeGameAction::Pick(Combo::Network, 1));
        for (w, h) in [(1280, 720), (1920, 1080)] {
            let fonts = fonts(&mut loader, h);
            let scale = crate::skin::UiScale::filling(w, h);
            let shown: Vec<String> = (0..netbox::PAGE_ROWS)
                .filter_map(|i| {
                    p.tree()
                        .find(&format!("lbNet{i}"))?
                        .text()
                        .map(str::to_string)
                })
                .collect();
            let shown = shown.join(" ");
            assert!(shown.contains(&advice), "{w}x{h}: {shown}");
            assert!(shown.contains(netbox::REFUSED), "{shown}");
            assert!(shown.contains("192.168.178.165:25000"), "{shown}");
            assert_eq!(
                p.tree().find("lbNetCode").and_then(|n| n.text()),
                Some(code.as_str())
            );
            for panel in [&p, &online] {
                let cut: Vec<_> = panel
                    .screen()
                    .overflowing(&fonts, scale)
                    .into_iter()
                    .filter(|o| {
                        [
                            "lbNet", "lbChat", "lbLevel", "cbLevel", "cbTeam", "btNet", "btChange",
                            "lbRow",
                        ]
                        .iter()
                        .any(|prefix| {
                            o.name.trim_start_matches("lb").starts_with(prefix)
                                || o.name.starts_with(prefix)
                        })
                    })
                    .collect();
                assert!(cut.is_empty(), "{w}x{h}: {cut:?}");
            }
        }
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

    #[allow(clippy::large_enum_variant)]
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
        let mut legacy;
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
            Ev::Click(A::Browse),
            Ev::Click(A::PickGame(1)),
            Ev::Click(A::Focus(Field::Password)),
            Ev::Type('x'),
            Ev::Click(A::Back),
            Ev::Wheel(3),
            Ev::Click(A::ScrollDown),
            Ev::Click(A::ScrollUp),
            Ev::Click(A::Box(Combo::Difficulty)),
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
                    // The hint bar is part of the page now: the whole draw is the panel's own
                    // flat screen (with the pointer where it is), not the old screen alone.
                    legacy = p.legacy_screen();
                    check(&mut p, &legacy, "hover");
                }
                Ev::Click(a) => {
                    let (x, y) = at(&p, a);
                    p.pointer_move(x, y);
                    legacy = p.legacy_screen();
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
