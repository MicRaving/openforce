// SPDX-License-Identifier: GPL-3.0-or-later
//! The mass-recall and empower-rune hooks (`docs/spec/SFSF-COMPAT.md` B, `docs/SFSF-PORTING.md`):
//! a mod's spell job teleports figures near a point, reads its owner's monuments and the figure
//! kind, and raises rune power. The script is loaded through the platform's event-script path and
//! answers only through the sim's own actions.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

pub const TWIN: &str = r#"
seen = ""
SFSF.Spells.Register(9001, {
    on_type = function(slot)
        local owner = SFSF.Figure.Owner(slot.caster)
        local at = SFSF.Figure.Position(slot.caster)
        local monuments = SFSF.Monuments.Owned(owner)
        local warrior = SFSF.Figure.IsWarrior(slot.caster)
        local before = SFSF.Player.RunePower(owner)
        SFSF.Figure.Teleport(901, at.x, at.y)
        SFSF.Figure.Teleport(902, at.x, at.y)
        SFSF.Player.AddRunePower(owner, 250)
        seen = "monuments " .. getn(monuments) .. " warrior " .. warrior ..
               " before " .. before
        slot:Done()
    end,
})
"#;

use std::collections::VecDeque;

use sf_game::rts::monument::Monument;
use sf_game::Cell;

#[test]
fn a_mod_teleports_two_figures_and_reads_monuments_warriors_and_rune_power() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "hooks12", TWIN) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    world
        .handlers
        .spells
        .insert_row(sfsf_common::spell_row(9000, 9001, &[]));
    world.rts.power.insert(1, (5_000, 10_000));
    // One race monument the player holds, and a bindstone that must not be in the list.
    let mut race = Monument {
        object: 7,
        kind: 0x303,
        cell: Cell::new(40, 40),
        angle: 0,
        owner: 1,
        capacity: 0,
        timer: 0,
        exit: None,
        progress: 0,
        duration: 0,
        power: 0,
        power_max: 0,
        queue: VecDeque::new(),
    };
    world.rts.monuments.insert(7, race.clone());
    race.object = 8;
    race.kind = 0x301;
    race.cell = Cell::new(41, 41);
    world.rts.monuments.insert(8, race);

    let mut caster = sfsf_common::unit(1, Cell::new(69, 265));
    caster.job.task = 11;
    world.insert(900, caster);
    let mut one = sfsf_common::unit(1, Cell::new(74, 270));
    one.job.task = 11;
    world.insert(901, one);
    world.insert(902, sfsf_common::unit(1, Cell::new(75, 270)));

    sfsf_common::cast(&mut world, 9000, 900, 0).expect("a slot for the mod line");
    sfsf_common::step_and_pump(&mut api, &mut world, 1);

    assert_eq!(
        sfsf_common::seen(&mut api),
        "monuments 1 warrior 1 before 5000",
        "{:?}",
        api.errors()
    );
    assert_eq!(world.rts.power_of(1).0, 5_250, "the rune power rose");
    let a = world.figure(901).expect("901 is there").cell;
    let b = world.figure(902).expect("902 is there").cell;
    assert_ne!(a, Cell::new(74, 270), "901 moved");
    assert_ne!(b, Cell::new(75, 270), "902 moved");
    assert_ne!(a, b, "two figures never share a cell");
    assert!(
        a.x.abs_diff(69) <= 10 && a.y.abs_diff(265) <= 10,
        "901 is near the caster: {a:?}"
    );
    assert!(
        b.x.abs_diff(69) <= 10 && b.y.abs_diff(265) <= 10,
        "902 is near the caster: {b:?}"
    );
    assert_eq!(world.figure(900).unwrap().cell, Cell::new(69, 265));
}
