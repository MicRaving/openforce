// SPDX-License-Identifier: GPL-3.0-or-later
//! The cast a script orders (`FigureCastSpell`, `FigureCastSpellToEntity`):
//! `SF2-SCRIPT-CMD-FIGURECASTSPELL`.
//!
//! GDS's four cast commands share one engine class, `CScriptActionFigureCastSpell`
//! (`FigureCastSpell`, `FigureCastSpellToEntity`, `TeamCastSpell`, `TeamCastSpellToEntity`,
//! `gdsactions.lua`), whose constructors are `(string caster, unsigned spell, float power,
//! string target, float x, float y)` (`0x00CFD270 [rtti]`) and the team form with the spell and
//! the power first (`0x00CFD360 [rtti]`). Execute `0x00A21830 [decomp]` splits on whether the
//! **caster** string is empty:
//!
//! - a tagged caster (`FigureCastSpell*`) resolves the tag to one living figure; a tag that names
//!   none casts nothing. The target is the target tag's *current* position when that string is
//!   given, else the action's `(X, Y)` point; a target tag that names nothing leaves the cast
//!   without a target. The figure form then calls `0x00862590 [decomp]`, which reads the caster's
//!   figure id and runs the **effect itself** through `0x0081C2F0 [decomp]` - the same entry the
//!   ordinary cast chain calls once its cast job has been paid (`SF2-RULES-E-CAST`) - with the
//!   action's own `power` word, not the caster's level power.
//! - an empty caster (`TeamCastSpell*`) resolves the team string instead and calls
//!   `0x008626F0 [decomp]` -> `0x0085BF60 [decomp]`, the per-spell-class effect dispatch with no
//!   caster entity at all.
//!
//! So a script cast pays **no** mana, starts no cast job and runs no range walk; the spell's own
//! effect applies at once, and the action's power is the one the effect scales by. The port has no
//! effect that runs without a caster entity, so a team cast is recorded as a request with its
//! reason (`sf2_script::Staging::casts`) and only the figure forms run the effect.

use crate::spells::CastTarget;
use crate::world::{EntityId, World};

impl World {
    /// A cast a script ordered (`src: 0x00A21830` -> `0x00862590` -> `0x0081C2F0`): the spell's
    /// effect starts at once, with the action's power, without mana, cooldown or a cast job.
    ///
    /// A caster that is not a living entity, or a spell the world's table does not hold, casts
    /// nothing (the refusals are the effect dispatch's own, `SF2-RULES-E-DISPATCH`).
    pub fn script_cast(
        &mut self,
        caster: EntityId,
        spell: u32,
        power: f32,
        target: CastTarget,
    ) -> bool {
        if !self.entity(caster).is_some_and(|entity| entity.alive) {
            return false;
        }
        self.start_effect(caster, spell, power, target)
    }
}
