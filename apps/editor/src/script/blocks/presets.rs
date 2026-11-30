// SPDX-License-Identifier: GPL-3.0-or-later
//! Ready-made patterns for the block bar: a preset inserts ordinary blocks (an event wrapper
//! with its condition and action lists filled the way the shipped scripts write them), so the
//! result is the same thing the palette inserts, only pre-filled.
//!
//! Every field name and default comes from the shipped scripts (`schema_data`), not from
//! invention: `PlayerUnitInRange{X, Y, Range, UpdateInterval}` is how the corpus marks an
//! area, `QuestState{QuestId, State = StateActive}` a running quest, `Respawn{UnitId, X, Y,
//! WaitTime}` a spawn, `Say{Tag, String}`/`Answer{Tag, String, AnswerId}` a dialog line.

use super::model::{Args, Block, Call, Expr, Field, Kind};

/// One pattern of the bar: its plain name, one sentence on what it gives, and the blocks it
/// builds.
pub struct Preset {
    /// A plain-language name ("Quest step solved"), not the Lua spelling.
    pub name: &'static str,
    /// What inserting it gives, in a few words.
    pub description: &'static str,
    build: fn() -> Vec<Block>,
}

impl Preset {
    /// The blocks the preset inserts.
    pub fn blocks(&self) -> Vec<Block> {
        (self.build)()
    }
}

/// The patterns of the bar, in the order they are listed.
pub fn all() -> &'static [Preset] {
    &[
        Preset {
            name: "One-time event",
            description: "runs its actions once, when one of the conditions becomes true",
            build: one_time_event,
        },
        Preset {
            name: "Quest step solved",
            description: "when a quest is in a state, solve it and begin the next one",
            build: quest_step,
        },
        Preset {
            name: "Player enters an area",
            description: "a condition that is true while the player stands near a point",
            build: player_enters_area,
        },
        Preset {
            name: "Act again after a delay",
            description: "a timer: stamp a name, and act when so many seconds have passed",
            build: timer,
        },
        Preset {
            name: "Spawn a figure on an event",
            description: "brings a unit onto the map when the conditions allow it",
            build: spawn,
        },
        Preset {
            name: "Dialog with answers",
            description: "what an NPC says when its dialog opens, with an answer to click",
            build: dialog,
        },
        Preset {
            name: "Set a flag",
            description: "an event whose action turns a named flag on (the scripts' variables)",
            build: set_flag,
        },
    ]
}

// -- builders ---------------------------------------------------------------

fn raw(text: &str) -> Expr {
    Expr::Raw(text.to_string())
}

fn call_expr(name: &str, fields: Vec<(&str, &str)>) -> Expr {
    Expr::Call(Box::new(Call {
        target: name.to_string(),
        args: Args::Table(
            fields
                .into_iter()
                .map(|(key, value)| Field {
                    key: Some(key.to_string()),
                    value: raw(value),
                })
                .collect(),
        ),
    }))
}

/// An event wrapper with its two lists: `name{Conditions = {...}, Actions = {...}}`. The
/// lists are table constructors of bare elements, so each entry is a field without a key.
fn event(name: &str, conditions: Vec<Expr>, actions: Vec<Expr>) -> Block {
    let elements = |values: Vec<Expr>| -> Vec<Field> {
        values
            .into_iter()
            .map(|value| Field { key: None, value })
            .collect()
    };
    Block::new(Kind::Call(Call {
        target: name.to_string(),
        args: Args::Table(vec![
            Field {
                key: Some("Conditions".to_string()),
                value: Expr::List(elements(conditions)),
            },
            Field {
                key: Some("Actions".to_string()),
                value: Expr::List(elements(actions)),
            },
        ]),
    }))
}

fn one_time_event() -> Vec<Block> {
    vec![event("OnOneTimeEvent", Vec::new(), Vec::new())]
}

fn quest_step() -> Vec<Block> {
    vec![event(
        "OnOneTimeEvent",
        vec![call_expr(
            "QuestState",
            vec![("QuestId", "0"), ("State", "StateActive")],
        )],
        vec![
            call_expr("QuestSolve", vec![("QuestId", "0")]),
            call_expr("QuestBegin", vec![("QuestId", "0")]),
        ],
    )]
}

fn player_enters_area() -> Vec<Block> {
    vec![event(
        "OnOneTimeEvent",
        vec![call_expr(
            "PlayerUnitInRange",
            vec![
                ("X", "0"),
                ("Y", "0"),
                ("Range", "5"),
                ("UpdateInterval", "15"),
            ],
        )],
        Vec::new(),
    )]
}

fn timer() -> Vec<Block> {
    vec![event(
        "OnOneTimeEvent",
        vec![call_expr(
            "IsGlobalTimeElapsed",
            vec![
                ("Name", "\"Timer\""),
                ("Seconds", "60"),
                ("UpdateInterval", "5"),
            ],
        )],
        vec![call_expr("SetGlobalTimeStamp", vec![("Name", "\"Timer\"")])],
    )]
}

fn spawn() -> Vec<Block> {
    // Respawn is the event wrapper itself: when its Conditions allow it, the NPC's UnitId
    // appears at X/Y, waiting WaitTime seconds between spawns.
    vec![Block::new(Kind::Call(Call {
        target: "Respawn".to_string(),
        args: Args::Table(vec![
            Field {
                key: Some("Conditions".to_string()),
                value: Expr::List(Vec::new()),
            },
            Field {
                key: Some("Actions".to_string()),
                value: Expr::List(Vec::new()),
            },
            Field {
                key: Some("UnitId".to_string()),
                value: raw("0"),
            },
            Field {
                key: Some("X".to_string()),
                value: raw("0"),
            },
            Field {
                key: Some("Y".to_string()),
                value: raw("0"),
            },
            Field {
                key: Some("WaitTime".to_string()),
                value: raw("3"),
            },
        ]),
    }))]
}

fn dialog() -> Vec<Block> {
    vec![event(
        "OnBeginDialog",
        Vec::new(),
        vec![
            call_expr("Say", vec![("Tag", "\"\""), ("String", "\"\"")]),
            call_expr(
                "Answer",
                vec![("Tag", "\"\""), ("String", "\"\""), ("AnswerId", "1")],
            ),
        ],
    )]
}

fn set_flag() -> Vec<Block> {
    vec![event(
        "OnOneTimeEvent",
        Vec::new(),
        vec![call_expr("SetNpcFlagTrue", vec![("Name", "\"Flag\"")])],
    )]
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::script::blocks::model::Tree;

    #[test]
    fn every_preset_prints_and_reparses_unchanged() {
        for preset in all() {
            let mut text = String::from("function CreateStateMachine()\n");
            {
                let blocks = preset.blocks();
                assert!(!blocks.is_empty(), "{} builds nothing", preset.name);
                for block in &blocks {
                    let mut one = String::new();
                    block.write(&mut one, "    ", "    ");
                    text.push_str("    ");
                    text.push_str(&one);
                    text.push('\n');
                }
            }
            text.push_str("end\n");
            let tree = Tree::parse(&text);
            assert_eq!(
                tree.print(),
                text,
                "{}: the preset's blocks do not survive a parse",
                preset.name
            );
            // And nothing fell back to a code block.
            assert_eq!(tree.census().code, 0, "{} has a code block", preset.name);
        }
    }

    #[test]
    fn the_quest_step_preset_has_the_shipped_fields() {
        let blocks = quest_step();
        let Kind::Call(event) = &blocks[0].kind else {
            panic!("not a call");
        };
        let Args::Table(fields) = &event.args else {
            panic!("not a table call");
        };
        assert_eq!(fields[0].key.as_deref(), Some("Conditions"));
        let Expr::List(conditions) = &fields[0].value else {
            panic!("conditions are not a list");
        };
        let Expr::Call(quest_state) = &conditions[0].value else {
            panic!("no condition call");
        };
        assert_eq!(quest_state.target, "QuestState");
        let Args::Table(quest_fields) = &quest_state.args else {
            panic!("not a table call");
        };
        assert_eq!(quest_fields[0].key.as_deref(), Some("QuestId"));
        assert_eq!(
            quest_fields[1].value.inline_text(),
            "StateActive",
            "the state the shipped scripts test for"
        );
    }

    #[test]
    fn preset_names_and_descriptions_are_plain_words() {
        for preset in all() {
            assert!(!preset.name.is_empty());
            assert!(
                !preset.description.is_empty() && preset.description.len() < 120,
                "{}",
                preset.description
            );
        }
    }
}
