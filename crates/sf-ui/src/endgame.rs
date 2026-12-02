// SPDX-License-Identifier: GPL-3.0-or-later
//! The end of a game: the notices the engine posts and the screen a session end shows (UIG-08).
//!
//! # What the original shows and when
//!
//! The end of a session has **two** visible parts, and which one appears depends on the game:
//!
//! * **The notice line.** The multiplayer/lobby trigger `0x00593E30` (with its team half
//!   `0x00593C40`) posts one of seven strings to the HUD's message line when a player or a team
//!   is defeated, a player leaves, or the local player/team is the last one standing:
//!   `0x1B90` "Player has left the game", `0x1B92` "You have been defeated", `0x1B93` "A player
//!   has been defeated", `0x1B94` "You have won", `0x1B95` "Your team has been defeated",
//!   `0x1B96` "A team has been defeated" (the whole line in that team's colour, from the table
//!   at `0x00B9214C + slot * 4`) and `0x1B97` "Your team has won". The single-player free game's
//!   end check `0x005862B0` posts `0x1B92` / `0x1B94` only. Nothing is torn down: the world
//!   keeps ticking and the flags latch (FREEGAME-01-07).
//! * **The score screen.** A session end builds the statistics panel
//!   (`<cont>UiStatistics`, `0x00599B80`) for the **free game / multiplayer** family when the
//!   session record's free-game byte is set; a campaign end reaches neither it nor any other
//!   panel - its end is the slot's extro video and then the main menu (`0x00583660`,
//!   PLAY-01-12, settled r43). Ours: [`SessionEnd::shows_score_screen`].
//!
//! # The team rules
//!
//! The engine keeps four team slots and runs the per-team half (`0x00593C40`) for each on every
//! pass. A slot whose members are all out latches once; its line is posted only when it has
//! **two or more members** (a one-member team's defeat is the player's own `0x1B92`): `0x1B95`
//! for the local player's team, else `0x1B96` drawn in the fallen team's colour (no name).
//! `0x1B97` asks that the local team still plays, has two or more members and every other team
//! is out; `0x1B94` that the local team has exactly one member and every other player is out
//! (FREEGAME-01-11).
//!
//! Ours are the rules above as pure functions, so the shell can call them with the world's
//! per-player defeat state alone. Nothing here reads the simulation.

use crate::text::UiStrings;

/// One of the engine's end notices, by its UI string id (see the module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EndKind {
    /// `0x1B90` "Player has left the game".
    PlayerLeft,
    /// `0x1B92` "You have been defeated".
    Defeated,
    /// `0x1B93` "A player has been defeated".
    PlayerDefeated,
    /// `0x1B94` "You have won".
    Won,
    /// `0x1B95` "Your team has been defeated".
    TeamLost,
    /// `0x1B96` "A team has been defeated" (drawn in that team's colour).
    TeamDefeated,
    /// `0x1B97` "Your team has won".
    TeamWon,
}

impl EndKind {
    /// Every notice, in the order the engine's ids run.
    pub const ALL: [EndKind; 7] = [
        EndKind::PlayerLeft,
        EndKind::Defeated,
        EndKind::PlayerDefeated,
        EndKind::Won,
        EndKind::TeamLost,
        EndKind::TeamDefeated,
        EndKind::TeamWon,
    ];

    /// The UI string id (chunk 2058), exact from the calls at `0x00593E30` / `0x00593C40` /
    /// `0x005862B0`.
    pub fn string_id(self) -> u16 {
        match self {
            EndKind::PlayerLeft => 0x1B90,
            EndKind::Defeated => 0x1B92,
            EndKind::PlayerDefeated => 0x1B93,
            EndKind::Won => 0x1B94,
            EndKind::TeamLost => 0x1B95,
            EndKind::TeamDefeated => 0x1B96,
            EndKind::TeamWon => 0x1B97,
        }
    }
}

/// The engine's four team slots.
pub const TEAM_SLOTS: u8 = 4;

/// The colour of each team slot (the dwords at `0x00B9214C + slot * 4`): blue, red, yellow,
/// green.
pub const TEAM_COLOURS: [[u8; 3]; TEAM_SLOTS as usize] = [
    [0x08, 0x04, 0xAB],
    [0xFF, 0x00, 0x00],
    [0xF0, 0xFF, 0x00],
    [0x0B, 0xE8, 0x00],
];

/// A notice as the engine hands it to the message line: the table's text, and for `0x1B96` the
/// text between the colour code of `team`'s slot and the code that ends it
/// (`%cRRGGBB`...`%d`; 0x008F6E50, 0x008F7110). The HUD draws such a run in the colour
/// ([`crate::hud::colour_run`]).
pub fn notice_text(strings: &UiStrings, kind: EndKind, team: Option<u8>) -> String {
    let text = strings.get(kind.string_id());
    let colour = team.and_then(|t| TEAM_COLOURS.get(usize::from(t)));
    match (kind, colour) {
        (EndKind::TeamDefeated, Some([r, g, b])) => format!("%c{r:02X}{g:02X}{b:02X}{text}%d"),
        _ => text,
    }
}

/// What kind of session ended, which decides whether a score screen exists (module doc).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SessionEnd {
    /// A campaign: the extro video, then the main menu; no statistics panel (PLAY-01-12).
    Campaign,
    /// A single-player free game: the statistics panel at the session end (`0x00599B80`).
    FreeGame,
    /// A multiplayer free game (the lobby family): the statistics panel too.
    Multiplayer,
}

impl SessionEnd {
    /// Whether the session end builds the statistics panel (`0x00599B80`'s free-game byte).
    pub fn shows_score_screen(self) -> bool {
        !matches!(self, SessionEnd::Campaign)
    }
}

/// One player's end state, as the team rules need it: the owner, the lobby's team byte and
/// whether the player is out (no bindstone and no live figure, `0x0096780E`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TeamPlayer {
    pub owner: u16,
    pub team: u8,
    pub out: bool,
}

/// The notice about the local player `me` itself (`0x00593E30`): `0x1B92` when it is out,
/// `0x1B94` when its team has no other member and every other player is out.
pub fn own_notices(me: u16, players: &[TeamPlayer]) -> Vec<EndKind> {
    let Some(local) = players.iter().find(|p| p.owner == me) else {
        return Vec::new();
    };
    if local.out {
        return vec![EndKind::Defeated];
    }
    let alone = players.iter().filter(|p| p.team == local.team).count() == 1;
    let mut others = players.iter().filter(|p| p.owner != me).peekable();
    if alone && others.peek().is_some() && others.all(|p| p.out) {
        return vec![EndKind::Won];
    }
    Vec::new()
}

/// One pass of the engine's team routine (`0x00593E30` over `0x00593C40`): the lines that
/// became due since the last pass, each with its team slot. `latched` holds one bit per slot
/// that has had its end, and starts at 0 with a game. Players of a team byte of [`TEAM_SLOTS`]
/// or more are alone in a team of their own: they count as other players, and have no line.
pub fn team_notices(me: u16, players: &[TeamPlayer], latched: &mut u8) -> Vec<(EndKind, u8)> {
    let Some(mine) = players.iter().find(|p| p.owner == me).map(|p| p.team) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for slot in 0..TEAM_SLOTS {
        let members = players.iter().filter(|p| p.team == slot).count();
        let all_out = players.iter().filter(|p| p.team == slot).all(|p| p.out);
        if members == 0 || !all_out || *latched & (1 << slot) != 0 {
            continue;
        }
        *latched |= 1 << slot;
        if members >= 2 {
            let kind = if slot == mine {
                EndKind::TeamLost
            } else {
                EndKind::TeamDefeated
            };
            out.push((kind, slot));
        }
    }
    if mine < TEAM_SLOTS && *latched & (1 << mine) == 0 {
        let members = players.iter().filter(|p| p.team == mine).count();
        let mut others = players.iter().filter(|p| p.team != mine).peekable();
        // Ours: a game nobody else took part in is not won (a team of all the players).
        if members >= 2 && others.peek().is_some() && others.all(|p| p.out) {
            *latched |= 1 << mine;
            out.push((EndKind::TeamWon, mine));
        }
    }
    out
}

/// The notice a client posts when **another** player is defeated (`0x1B93`; the same trigger
/// posts the local `0x1B92` / `0x1B94` through [`team_notices`]).
pub fn other_player_defeated() -> EndKind {
    EndKind::PlayerDefeated
}

#[cfg(test)]
mod tests {
    use super::*;

    fn player(owner: u16, team: u8, out: bool) -> TeamPlayer {
        TeamPlayer { owner, team, out }
    }

    #[test]
    fn the_notice_ids_are_the_engines() {
        // 0x00593E30 / 0x00593C40 / 0x005862B0.
        assert_eq!(EndKind::PlayerLeft.string_id(), 0x1B90);
        assert_eq!(EndKind::Defeated.string_id(), 0x1B92);
        assert_eq!(EndKind::PlayerDefeated.string_id(), 0x1B93);
        assert_eq!(EndKind::Won.string_id(), 0x1B94);
        assert_eq!(EndKind::TeamLost.string_id(), 0x1B95);
        assert_eq!(EndKind::TeamDefeated.string_id(), 0x1B96);
        assert_eq!(EndKind::TeamWon.string_id(), 0x1B97);
    }

    #[test]
    fn a_team_needs_two_members_for_a_team_notice() {
        // 0x00593C40 skips a slot with fewer than two members: its defeat is the player's own.
        let alone = [player(1, 0, true), player(2, 1, false)];
        assert_eq!(own_notices(1, &alone), vec![EndKind::Defeated]);
        assert_eq!(team_notices(1, &alone, &mut 0), Vec::new());
        let pair = [player(1, 0, true), player(2, 0, true), player(3, 1, false)];
        assert_eq!(team_notices(1, &pair, &mut 0), vec![(EndKind::TeamLost, 0)]);
        // A team-mate still in: only the player's own line.
        let half = [player(1, 0, true), player(2, 0, false), player(3, 1, false)];
        assert_eq!(own_notices(1, &half), vec![EndKind::Defeated]);
        assert_eq!(team_notices(1, &half, &mut 0), Vec::new());
    }

    /// FREEGAME-01-11: another team's fall is announced when it happens, once, while
    /// the local game goes on.
    #[test]
    fn another_teams_fall_is_announced_once_with_its_slot() {
        let mut latched = 0;
        let mut rows = [
            player(1, 0, false),
            player(2, 2, false),
            player(3, 2, true),
            player(4, 3, false),
        ];
        assert_eq!(team_notices(1, &rows, &mut latched), Vec::new());
        rows[1].out = true;
        assert_eq!(
            team_notices(1, &rows, &mut latched),
            vec![(EndKind::TeamDefeated, 2)]
        );
        assert_eq!(team_notices(1, &rows, &mut latched), Vec::new(), "once");
        // The one-member team's fall latches without a line.
        rows[3].out = true;
        assert_eq!(team_notices(1, &rows, &mut latched), Vec::new());
        assert_eq!(own_notices(1, &rows), vec![EndKind::Won]);
    }

    /// `0x1B94` is the one-member team's, `0x1B97` the larger team's: never both. This replaces
    /// the earlier expectation `[Won, TeamWon]` for a two-member team, which the engine's
    /// member-count test (`+0x500 == 1`) rules out.
    #[test]
    fn a_win_is_the_players_alone_or_the_teams() {
        let solo = [
            player(1, 0, false),
            player(2, 1, true),
            player(3, 0x82, true),
        ];
        assert_eq!(own_notices(1, &solo), vec![EndKind::Won]);
        assert_eq!(team_notices(1, &solo, &mut 0), Vec::new());
        for mate_out in [false, true] {
            let rows = [
                player(1, 0, false),
                player(2, 0, mate_out),
                player(3, 1, true),
                player(4, 1, true),
            ];
            assert_eq!(own_notices(1, &rows), Vec::new());
            assert_eq!(
                team_notices(1, &rows, &mut 0),
                vec![(EndKind::TeamDefeated, 1), (EndKind::TeamWon, 0)]
            );
        }
        // 0x1B97 does not ask the local player to be alive, only its team.
        let rows = [player(1, 0, true), player(2, 0, false), player(3, 1, true)];
        assert_eq!(team_notices(1, &rows, &mut 0), vec![(EndKind::TeamWon, 0)]);
        // A team of everybody has beaten nobody (ours).
        let all = [player(1, 0, false), player(2, 0, false)];
        assert_eq!(team_notices(1, &all, &mut 0), Vec::new());
    }

    #[test]
    fn a_campaign_end_has_no_score_screen() {
        // PLAY-01-12: the extro is the campaign's end; the statistics panel is the free game's.
        assert!(!SessionEnd::Campaign.shows_score_screen());
        assert!(SessionEnd::FreeGame.shows_score_screen());
        assert!(SessionEnd::Multiplayer.shows_score_screen());
    }

    #[test]
    fn only_the_other_teams_line_is_coloured() {
        let strings = UiStrings::default();
        let plain = strings.get(EndKind::TeamDefeated.string_id());
        let line = notice_text(&strings, EndKind::TeamDefeated, Some(1));
        assert_eq!(line, format!("%cFF0000{plain}%d"));
        assert_eq!(
            crate::hud::colour_run(&line),
            (plain.as_str(), Some(TEAM_COLOURS[1]))
        );
        let own = notice_text(&strings, EndKind::TeamLost, Some(1));
        assert_eq!(own, strings.get(EndKind::TeamLost.string_id()));
        assert_eq!(crate::hud::colour_run(&own), (own.as_str(), None));
    }
}
