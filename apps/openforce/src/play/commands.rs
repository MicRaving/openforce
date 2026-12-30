// SPDX-License-Identifier: GPL-3.0-or-later
//! The command strip's tools (H10, H11 - ours, UI-01-70/71): the click tools for Move, Attack and
//! Patrol, and the Hold and follower-role switches on the selection.
//!
//! The strip's clicks are player commands like any other: they are recorded into the sim's queue
//! (`sf_game::Command`, PERF-02-multicore) and applied at the next tick's start.

use sf_game::orders::{Order, OrderMode};
use sf_game::stance::FollowerRole;
use sf_game::{Cell, Command};
use sf_render::LiveKey;
use sf_ui::{CommandMode, StripState};

use super::Game;

impl Game {
    /// A strip button was clicked.
    pub(super) fn strip_click(&mut self, mode: CommandMode) {
        match mode {
            CommandMode::Move | CommandMode::Attack | CommandMode::Patrol => {
                // The same button again puts the tool away.
                self.command_tool = if self.command_tool == Some(mode) {
                    None
                } else {
                    Some(mode)
                };
                self.armed = None;
            }
            CommandMode::Hold => {
                let group = self.order_group();
                let hold = !group
                    .iter()
                    .all(|s| self.figure(*s).is_some_and(|f| f.hold));
                for slot in group {
                    self.queue(Command::Hold { figure: slot, hold });
                }
            }
            CommandMode::Role => {
                let followers = self.selected_followers();
                let next = followers
                    .first()
                    .and_then(|s| self.figure(*s))
                    .map_or(FollowerRole::Auto, |f| f.role.next());
                for slot in followers {
                    self.queue(Command::FollowerRole {
                        figure: slot,
                        role: next,
                    });
                }
            }
        }
    }

    /// The selected figures of the player that follow a master.
    fn selected_followers(&self) -> Vec<u16> {
        self.order_group()
            .into_iter()
            .filter(|s| self.figure(*s).is_some_and(|f| f.master != 0))
            .collect()
    }

    /// The left click of a command tool on a ground cell. Shift keeps the tool and, for Patrol
    /// and Attack, adds a waypoint. Returns whether a tool consumed the click.
    pub(super) fn command_click(&mut self, cell: Cell) -> bool {
        let Some(tool) = self.command_tool else {
            return false;
        };
        let shift = self.held.is(LiveKey::Shift);
        let mode = if shift {
            OrderMode::Queue
        } else {
            OrderMode::Now
        };
        let order = match tool {
            CommandMode::Move => Order::Walk {
                to: cell,
                run: true,
            },
            CommandMode::Attack => Order::AttackMove { to: cell },
            _ => Order::Patrol { to: cell },
        };
        let group = self.order_group();
        eprintln!(
            "spellforce: {} figure(s) {tool:?} to ({}, {}){}",
            group.len(),
            cell.x,
            cell.y,
            if shift { " (waypoint)" } else { "" }
        );
        for &slot in &group {
            if self
                .figure(slot)
                .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::FOLLOW))
            {
                self.queue(Command::Follow {
                    figure: slot,
                    master: None,
                });
            }
        }
        match order {
            Order::AttackMove { to } if !shift => self.order_attack_move(group, to),
            _ => {
                for slot in group {
                    self.queue(Command::Issue {
                        figure: slot,
                        order,
                        mode,
                    });
                }
            }
        }
        // Shift keeps the tool for the next waypoint.
        if !shift {
            self.command_tool = None;
        }
        true
    }

    /// Put the command tool away (Escape, right click).
    pub(super) fn drop_command_tool(&mut self) -> bool {
        self.command_tool.take().is_some()
    }

    /// What the strip shows for the selection.
    pub(super) fn strip_state(&self) -> StripState {
        let group = self.order_group();
        let followers = self.selected_followers();
        let role = followers
            .first()
            .and_then(|s| self.figure(*s))
            .map_or(0, |f| match f.role {
                FollowerRole::Auto => 0,
                FollowerRole::Aggressive => 1,
                FollowerRole::Defensive => 2,
            });
        StripState {
            visible: !group.is_empty(),
            armed: self.command_tool,
            hold: !group.is_empty()
                && group
                    .iter()
                    .all(|s| self.figure(*s).is_some_and(|f| f.hold)),
            role,
            followers: !followers.is_empty(),
        }
    }
}
