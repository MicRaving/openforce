// SPDX-License-Identifier: GPL-3.0-or-later
//! The script variable database and the quest book (SCRIPT-01 section 4).
//!
//! Variables are ints or strings keyed by name and scope; flags are the ints 0 and 1. Timestamps
//! (`SetNpcTimeStamp`) are the tick they were set on. Reads are cached by the pollers, not here.
//!
//! A save keeps the table as player-DB chunk `0x07F5` and the quest book as `0x0812`
//! (SCRIPT-01-T2); [`Vars`] holds what those chunks hold, so a save writes them back whole.

use std::collections::BTreeMap;

use sf_gamesave::scripts::{QuestBook, QuestRow, HUMAN_PLAYER};

/// A stored variable.
#[derive(Clone, Debug, PartialEq)]
pub enum VarValue {
    Int(i64),
    Str(String),
    /// A row the save holds with no value (type byte 0).
    Nil,
}

/// Quest states (`kDbQuestState`, SCRIPT-01-20).
pub mod quest_state {
    pub const UNKNOWN: u8 = 0;
    pub const UNSOLVABLE: u8 = 1;
    pub const KNOWN: u8 = 2;
    pub const ACTIVE: u8 = 3;
    pub const SOLVED: u8 = 4;
}

/// Who a variable belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Scope {
    /// One value for the whole game (player 0 in the save).
    Global,
    /// One value per npc id.
    Npc(u32),
    /// The active player.
    Player,
    /// Another player number a loaded save holds rows for; kept so the save writes them back.
    Seat(u32),
}

/// The variable db and the quest book.
#[derive(Clone, Debug)]
pub struct Vars {
    map: BTreeMap<(Scope, String), VarValue>,
    quests: BTreeMap<u32, u8>,
    /// The player number the active player's rows carry in a save.
    player: u32,
    /// The quest rows as the save held them (their order index, counter, other players' rows).
    book: QuestBook,
}

impl Default for Vars {
    fn default() -> Self {
        Vars {
            map: BTreeMap::new(),
            quests: BTreeMap::new(),
            player: HUMAN_PLAYER,
            book: QuestBook::default(),
        }
    }
}

impl Vars {
    pub fn get(&self, scope: Scope, name: &str) -> Option<&VarValue> {
        self.map.get(&(scope, name.to_string()))
    }

    pub fn set(&mut self, scope: Scope, name: &str, value: VarValue) {
        self.map.insert((scope, name.to_string()), value);
    }

    pub fn reset(&mut self, scope: Scope, name: &str) {
        self.map.remove(&(scope, name.to_string()));
    }

    pub fn quest(&self, id: u32) -> u8 {
        self.quests
            .get(&id)
            .copied()
            .unwrap_or(quest_state::UNKNOWN)
    }

    pub fn set_quest(&mut self, id: u32, state: u8) {
        self.quests.insert(id, state);
    }

    /// Number of variables set.
    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }

    /// Every variable in order (scope, then name).
    pub fn iter(&self) -> impl Iterator<Item = (&Scope, &str, &VarValue)> {
        self.map.iter().map(|((s, n), v)| (s, n.as_str(), v))
    }

    /// The player number the active player's variables and quests carry in a save.
    pub fn player(&self) -> u32 {
        self.player
    }

    /// Set the active player's number (when the quest book does not name it).
    pub fn set_player(&mut self, player: u32) {
        self.player = player;
    }

    /// The scope a save row's player number stands for.
    pub fn scope_of_player(&self, player: u32) -> Scope {
        if player == 0 {
            Scope::Global
        } else if player == self.player {
            Scope::Player
        } else {
            Scope::Seat(player)
        }
    }

    /// The player number a scope is written under.
    pub fn player_of_scope(&self, scope: Scope) -> u32 {
        match scope {
            Scope::Global | Scope::Npc(_) => 0,
            Scope::Player => self.player,
            Scope::Seat(n) => n,
        }
    }

    /// Replace the quest book with the one a save holds. The active player is the first player
    /// the book names (or the human player when it is empty).
    pub fn load_quest_book(&mut self, book: QuestBook) {
        if let Some(p) = book.rows.iter().map(|r| r.player).find(|&p| p != 0) {
            self.player = p;
        }
        self.quests = book
            .rows
            .iter()
            .filter(|r| r.player == self.player)
            .map(|r| (r.quest, r.state.min(u32::from(u8::MAX)) as u8))
            .collect();
        self.book = book;
    }

    /// The quest book as a save writes it: the rows the save held with the states the scripts
    /// have since set, and a new row (next running index) for each quest first seen since.
    pub fn quest_book(&self) -> QuestBook {
        let mut book = self.book.clone();
        let mut seen = std::collections::BTreeSet::new();
        for row in &mut book.rows {
            if row.player != self.player {
                continue;
            }
            seen.insert(row.quest);
            let state = u32::from(self.quest(row.quest));
            if state == u32::from(quest_state::SOLVED) && row.state != state {
                row.counter = row.counter.saturating_add(1);
            }
            row.state = state;
        }
        for (&quest, &state) in &self.quests {
            if seen.contains(&quest) || state == quest_state::UNKNOWN {
                continue;
            }
            let order = u16::try_from(book.head).unwrap_or(u16::MAX);
            book.head = book.head.saturating_add(1);
            book.rows.push(QuestRow {
                player: self.player,
                quest,
                state: u32::from(state),
                counter: u16::from(state == quest_state::SOLVED),
                order,
                spare: 0,
            });
        }
        book.rows.sort_by_key(|r| (r.player, r.quest));
        book
    }
}
