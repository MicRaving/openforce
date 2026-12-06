// SPDX-License-Identifier: GPL-3.0-or-later
//! The script's cast commands (`SF2-SCRIPT-CMD-FIGURECASTSPELL`): `FigureCastSpell`,
//! `FigureCastSpellToEntity`, `TeamCastSpell`, `TeamCastSpellToEntity`.
//!
//! All four build `CScriptActionFigureCastSpell` (`gdsactions.lua`), with the caster first
//! (`0x00CFD270 [rtti]`: `(string caster, unsigned spell, float power, string target, float x,
//! float y)`) or, for the team forms, the spell and its power first (`0x00CFD360 [rtti]`:
//! `(unsigned spell, float power, string team, string target, float x, float y)`). Execute
//! `0x00A21830 [decomp]` picks the branch by whether the **caster** string is empty, and the
//! constructor arity is what fills the fields, so the port tells the forms apart by the type of the
//! first argument: a string is a figure cast, a number is a team cast.
//!
//! - Figure form: the tag resolves to one living entity - a tag that names none casts nothing -
//!   and the cast runs at once through [`sf2_game::World::script_cast`], aimed at the target tag's
//!   entity when that string is given and at the `(X, Y)` point otherwise (`src: 0x00862590
//!   [decomp]`). The action's own power is the one the effect scales by.
//! - Team form: the engine resolves the team and calls the per-spell-class dispatch with **no
//!   caster entity** (`src: 0x008626F0` -> `0x0085BF60 [decomp]`). The port's effect pipeline
//!   attributes every effect to a caster, so the request is recorded in
//!   [`crate::Staging::casts`] with its reason instead of being run.
//!
//! Either way a script cast pays no mana, starts no cast job and walks nowhere
//! (`SF2-RULES-E-CAST` is the player's chain, not this one).

use crate::arg::Arg;
use sf2_game::spells::CastTarget;

use super::{number, GameWorld};

/// A `TeamCastSpell{,ToEntity}` request (`SF2-SCRIPT-CMD-FIGURECASTSPELL`): the team form of
/// `CScriptActionFigureCastSpell`, kept for a caster that the port's effect pipeline cannot name.
#[derive(Debug, Clone, PartialEq)]
pub struct TeamCast {
    /// The team name the action passed (`Team = ...` in the class's text form).
    pub team: String,
    /// The spell record's id.
    pub spell: u32,
    /// The action's power word.
    pub power: f32,
    /// The point the cast aims at: the target tag's position when one was given, else `(X, Y)`.
    /// `None` when a target tag named no living entity.
    pub target: Option<[f32; 2]>,
}

impl GameWorld {
    /// `FigureCastSpell{,ToEntity}` / `TeamCastSpell{,ToEntity}`
    /// (`CScriptActionFigureCastSpell`, Execute `0x00A21830`).
    pub(crate) fn figure_cast_spell(&mut self, args: &[Arg]) {
        match args.first() {
            Some(Arg::Str(caster)) => self.figure_cast(caster, args),
            Some(_) => self.team_cast(args),
            None => {}
        }
    }

    /// The figure form: caster tag, spell, power, target tag, `X`, `Y`.
    fn figure_cast(&mut self, caster: &str, args: &[Arg]) {
        if caster.is_empty() {
            return;
        }
        let Some(caster) = self
            .world
            .living_tagged(caster)
            .next()
            .map(|entity| entity.id)
        else {
            return;
        };
        let Some(spell) = args.get(1).and_then(Arg::as_int) else {
            return;
        };
        let power = args.get(2).and_then(Arg::as_f64).unwrap_or(0.0) as f32;
        let target = match args.get(3).and_then(Arg::as_str) {
            // The target tag's entity; a tag that names none leaves the cast without a target,
            // as the handler's default record does.
            Some(tag) if !tag.is_empty() => self
                .world
                .living_tagged(tag)
                .next()
                .map_or(CastTarget::None, |entity| CastTarget::Figure(entity.id)),
            // No target tag: the action's own point (`ktXPosParam`/`ktYPosParam`).
            _ => CastTarget::Ground([number(args, 4), number(args, 5)]),
        };
        let spell = u32::try_from(spell).unwrap_or(0);
        self.world.script_cast(caster, spell, power, target);
    }

    /// The team form: spell, power, team, target tag, `X`, `Y`.
    fn team_cast(&mut self, args: &[Arg]) {
        let Some(spell) = args.first().and_then(Arg::as_int) else {
            return;
        };
        let power = args.get(1).and_then(Arg::as_f64).unwrap_or(0.0) as f32;
        let Some(team) = args.get(2).and_then(Arg::as_str) else {
            return;
        };
        if team.is_empty() {
            return;
        }
        let target = match args.get(3).and_then(Arg::as_str) {
            Some(tag) if !tag.is_empty() => self
                .world
                .living_tagged(tag)
                .next()
                .map(|entity| [entity.position[0], entity.position[2]]),
            _ => Some([number(args, 4), number(args, 5)]),
        };
        self.staging.casts.push(TeamCast {
            team: team.to_string(),
            spell: u32::try_from(spell).unwrap_or(0),
            power,
            target,
        });
    }
}
