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
//!   `0x1B96` "A team has been defeated" (the team's name follows it, from the table at
//!   `0x00B9214C + slot * 4`) and `0x1B97` "Your team has won". The single-player free game's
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
//! `0x00593C40` reports a team's defeat only when the team had **two or more members** (a
//! one-member team's defeat is the player's own `0x1B92`) and every member is out; the local
//! player's team reads `0x1B95`, any other `0x1B96` + the team's name. `0x00593E30` posts
//! `0x1B94` when every *other* player's record is out, and `0x1B97` when the local team has two
//! or more members and every other team is out. Both may fire in one trigger.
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
    /// `0x1B96` "A team has been defeated" (the team's name follows).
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

    /// Whether the notice names a team after it (`0x1B96` only, `0x00593C40`).
    pub fn names_team(self) -> bool {
        self == EndKind::TeamDefeated
    }
}

/// The notice as the HUD's message line shows it: the table's text, and for `0x1B96` the team's
/// name after it.
pub fn notice_text(strings: &UiStrings, kind: EndKind, team: Option<&str>) -> String {
    let mut text = strings.get(kind.string_id());
    if kind.names_team() {
        if let Some(team) = team.filter(|t| !t.is_empty()) {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(team);
        }
    }
    text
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

/// The notices the engine posts for the local player `me` (the order `0x00593E30` posts them):
/// the player's own defeat or win first, then the team's defeat or win. A team needs two or
/// more members for a team notice; a one-member team's defeat is only the player's `0x1B92`.
pub fn team_notices(me: u16, players: &[TeamPlayer]) -> Vec<EndKind> {
    let Some(local) = players.iter().find(|p| p.owner == me) else {
        return Vec::new();
    };
    let team = local.team;
    let members: Vec<&TeamPlayer> = players.iter().filter(|p| p.team == team).collect();
    let team_size = members.len();
    let team_out = members.iter().all(|p| p.out);
    let others: Vec<&TeamPlayer> = players.iter().filter(|p| p.owner != me).collect();
    let others_out = others.iter().all(|p| p.out);
    let other_teams_out = players.iter().filter(|p| p.team != team).all(|p| p.out);
    let mut out = Vec::new();
    if local.out {
        out.push(EndKind::Defeated);
        if team_size >= 2 && team_out {
            out.push(EndKind::TeamLost);
        }
    } else {
        if others_out {
            out.push(EndKind::Won);
        }
        if team_size >= 2 && other_teams_out {
            out.push(EndKind::TeamWon);
        }
    }
    out
}

/// The notice a client posts when **another** player is defeated (`0x1B93`; the same trigger
/// posts the local `0x1B92` / `0x1B94` through [`team_notices`]).
pub fn other_player_defeated() -> EndKind {
    EndKind::PlayerDefeated
}

/// The team a client's notice names, for `0x1B96`: the defeated team's own name (the string id
/// table `0x00B9214C + slot * 4`, which the lobby's team buttons hold). Ours passes the name
/// the free-game screen already shows for the team.
pub fn defeated_team_name(teams: &[Option<String>], slot: usize) -> Option<&str> {
    teams.get(slot).and_then(Option::as_deref)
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
        assert!(EndKind::TeamDefeated.names_team());
        assert!(!EndKind::TeamLost.names_team());
    }

    #[test]
    fn a_team_needs_two_members_for_a_team_notice() {
        // 0x00593C40 skips a slot with fewer than two members: its defeat is the player's own.
        assert_eq!(
            team_notices(1, &[player(1, 0, true)]),
            vec![EndKind::Defeated]
        );
        assert_eq!(
            team_notices(1, &[player(1, 0, true), player(2, 1, false)]),
            vec![EndKind::Defeated]
        );
        assert_eq!(
            team_notices(
                1,
                &[player(1, 0, true), player(2, 0, true), player(3, 1, false)]
            ),
            vec![EndKind::Defeated, EndKind::TeamLost]
        );
    }

    #[test]
    fn the_last_player_standing_wins_and_a_two_member_team_wins_through_its_team() {
        // The solo win: every other player out (0x1B94); the team arm needs two members.
        assert_eq!(
            team_notices(
                1,
                &[player(1, 0, false), player(2, 1, true), player(3, 2, true)]
            ),
            vec![EndKind::Won]
        );
        // A two-member team: a live teammate means the player is not the last one, so only
        // 0x1B97 fires; when the teammate is out too, both fire (the engine's two branches).
        assert_eq!(
            team_notices(
                1,
                &[
                    player(1, 0, false),
                    player(2, 0, false),
                    player(3, 1, true),
                    player(4, 1, true),
                ]
            ),
            vec![EndKind::TeamWon]
        );
        assert_eq!(
            team_notices(
                1,
                &[
                    player(1, 0, false),
                    player(2, 0, true),
                    player(3, 1, true),
                    player(4, 1, true),
                ]
            ),
            vec![EndKind::Won, EndKind::TeamWon]
        );
    }

    #[test]
    fn a_campaign_end_has_no_score_screen() {
        // PLAY-01-12: the extro is the campaign's end; the statistics panel is the free game's.
        assert!(!SessionEnd::Campaign.shows_score_screen());
        assert!(SessionEnd::FreeGame.shows_score_screen());
        assert!(SessionEnd::Multiplayer.shows_score_screen());
    }

    #[test]
    fn only_a_defeated_team_is_named() {
        let strings = UiStrings::default();
        let text = notice_text(&strings, EndKind::TeamDefeated, Some("The Order"));
        // A table-less test table has no rows; the engine's lookup marker still precedes the
        // team's name, and only 0x1B96 appends it.
        assert!(text.ends_with("The Order"), "{text}");
        let plain = notice_text(&strings, EndKind::TeamLost, Some("The Order"));
        assert!(!plain.contains("The Order"), "{plain}");
    }
}
