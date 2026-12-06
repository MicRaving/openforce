// SPDX-License-Identifier: GPL-3.0-or-later
//! The adapter's side of the save format (`SF2-SAVE-SCRIPT`): what [`GameWorld`] keeps beside the
//! world, and the encodings of that and of the script main's snapshot.

use std::collections::{BTreeMap, BTreeSet};

use sf2_game::{codec_enum, codec_struct, World};

use super::{
    EffectRequest, GameOver, GameWorld, LookAt, MinimapAlert, SoundRequest, Staging, TeamCast,
    WalkOrder, WalkTarget,
};
use crate::runtime::{ConditionState, ScriptSnapshot, TimerRec};

/// What the adapter keeps beside the world.
#[derive(Debug, Clone, PartialEq)]
pub struct GameWorldNotes {
    /// Calls the world did not model, with counts.
    pub unmodelled: BTreeMap<String, u64>,
    /// Entities `FigureVanish` removed.
    pub vanished: usize,
    /// The last `FigureLookAt` per tag.
    pub look_at: BTreeMap<String, LookAt>,
    /// The walk orders in call order.
    pub orders: Vec<WalkOrder>,
    /// The tags told to hold their position.
    pub holding: BTreeSet<String>,
    /// Spawns skipped for want of a layer stack.
    pub spawns_skipped: u64,
    /// What the cutscenes asked of the picture.
    pub staging: Staging,
}

impl GameWorld {
    /// A copy of the adapter's own state.
    #[must_use]
    pub fn notes(&self) -> GameWorldNotes {
        // Destructured in full: a field added to the adapter does not compile until it is saved.
        let Self {
            world: _,
            stack: _,
            unmodelled,
            vanished,
            look_at,
            orders,
            holding,
            spawns_skipped,
            staging,
            speech: _,
            take_files: _,
        } = self;
        GameWorldNotes {
            unmodelled: unmodelled.clone(),
            vanished: *vanished,
            look_at: look_at.clone(),
            orders: orders.clone(),
            holding: holding.clone(),
            spawns_skipped: *spawns_skipped,
            staging: staging.clone(),
        }
    }

    /// Replace the world and the adapter's own state; the layer stack and the speech files stay.
    pub fn restore(&mut self, world: World, notes: GameWorldNotes) {
        self.world = world;
        self.unmodelled = notes.unmodelled;
        self.vanished = notes.vanished;
        self.look_at = notes.look_at;
        self.orders = notes.orders;
        self.holding = notes.holding;
        self.spawns_skipped = notes.spawns_skipped;
        self.staging = notes.staging;
    }
}

codec_enum!(LookAt { 0 => Direction { 0: angle }, 1 => Entity { 0: tag } });
codec_enum!(WalkTarget { 0 => Point { 0: at }, 1 => Tag { 0: tag } });
codec_struct!(WalkOrder {
    tag,
    mode,
    run,
    cutscene,
    target,
});
codec_struct!(GameWorldNotes {
    unmodelled,
    vanished,
    look_at,
    orders,
    holding,
    spawns_skipped,
    staging,
});
codec_struct!(EffectRequest {
    tag,
    file,
    at_position,
    start,
});
codec_struct!(SoundRequest {
    file,
    looped,
    position,
    falloff,
    start,
});
codec_struct!(GameOver {
    player,
    avatar,
    text
});
codec_struct!(MinimapAlert { at, kind });
codec_struct!(TeamCast {
    team,
    spell,
    power,
    target
});
codec_struct!(Staging {
    render_only,
    weapons_hidden,
    talking,
    camera,
    tutorial_camera,
    effects,
    sounds,
    game_over,
    alerts,
    camera_behind,
    casts,
});
codec_struct!(TimerRec { timestamp, running });
codec_struct!(ConditionState {
    interval,
    counter,
    truth,
    previous,
});
codec_struct!(ScriptSnapshot {
    now,
    rng,
    say_finished,
    say_inhibit,
    say_left,
    say_queue,
    stores,
    timers,
    fired_transitions,
    graph,
    currents,
    conditions,
});
