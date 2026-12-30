// SPDX-License-Identifier: GPL-3.0-or-later
//! The reachability probe: what a front answers when it is asked about a command with **no
//! parameters at all**, and how long it may take to say so.
//!
//! The three fronts (`apps/sfkit/tests/fronts.rs`) ask every registry command with `{}` to prove
//! that each one is reachable through the CLI, the control channel and MCP. That is a *reach*
//! question, not a *work* question: a probe must never convert, pack, measure, walk a curated
//! folder or open a window. It has to answer at once, with either a dry answer or a refusal that
//! names what is missing.
//!
//! `pack.build` and `pack.measure` already answered `{}` at once (pack-r44). The rest are
//! classified here, in one table next to the registry, so the rule is stated once and the test
//! can hold every command to it:
//!
//! * [`Probe::Dry`] - the handler answers `{}` without doing the work: a refusal that names what
//!   the command needs, or a dry answer. The handler itself enforces it.
//! * [`Probe::Bounded`] - the handler answers `{}` by doing a small amount of work that is part
//!   of the answer (a flat 32x32 world, a schema check). Still answers at once.
//! * [`Probe::Census`] - a read-only census of a corpus, which is what the command exists to
//!   do. A **front probe never runs one**: the front test points every corpus variable at an
//!   empty scratch folder, so the census answers its stated "not present" skip at once and the
//!   probe measures reachability, not corpus size or machine load (owner row 2026-11-25: the
//!   `fronts` gate timed out on whole-corpus verifications). The class is still recorded here,
//!   so the table says which commands would walk, and their own tests run the walk.
//! * [`Probe::Needs`] - a parameter the schema marks `required` is absent, so the registry's own
//!   [`commands::validate_params`] refuses before the handler runs.
//!
//! A command whose probe is not classified fails [`probe_class_of`]; the registry test in
//! `commands.rs` and the front test both read this table, so a new command cannot slip in
//! unclassified.

use crate::commands::{self, CommandSpec};

/// How a command answers a parameterless probe.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Probe {
    /// Refuses or answers dryly, without doing the work.
    Dry,
    /// Does a small, bounded amount of work (the answer itself).
    Bounded,
    /// Walks the local corpus read-only and reports; never converts or writes the game folder.
    Census,
    /// The registry refuses it first: a `required` parameter is missing.
    Needs,
}

/// The time a [`Probe::Dry`] or [`Probe::Bounded`] probe may take on any front, in milliseconds.
///
/// A dry probe is a directory test and a bounded one is a flat world (a few milliseconds), but
/// the fronts run side by side with the machine's other work - another lane's converter, a game
/// window, a build - and a cold file cache costs a second or two on this machine. 15 s is far
/// above any honest probe (measured: the slowest is `mods.list`, 2.5-4 s, and a render refusal at
/// 1.5 s under load) and far below the work it guards (a conversion is minutes, a match about a
/// minute, a full census 4-60 s), so a command that starts doing the work still fails by name.
///
/// A front asks a probe **again** when one window is missed (`PROBE_ATTEMPTS` in
/// `apps/sfkit/tests/fronts.rs`): a lane machine can starve a process for a whole window
/// (2026-12-01: the control channel could not accept a loopback connection in 15 s while the
/// handler refuses at once), and the work this guards misses the second window too.
pub const PROBE_BUDGET_MS: u128 = 15_000;

/// The time a [`Probe::Census`] may take **when a caller really asks it to walk a corpus**, in
/// milliseconds: its own tests and the gate, never the front probe (that one runs against an
/// empty scratch corpus and is held to [`PROBE_BUDGET_MS`]).
pub const CENSUS_BUDGET_MS: u128 = 180_000;

/// The class of one command's parameterless probe.
///
/// The match is exhaustive over the registry's ids: a new command must be classified here
/// before it compiles, and the `_` arm is a compile-time witness that every id is listed.
pub fn probe_class_of(spec: &CommandSpec) -> Option<Probe> {
    let class = match spec.id {
        // Identity and discovery: pure answers.
        "tool.version" | "echo" | "command.list" | "command.help" => Probe::Bounded,
        // The tuning keys: a read of the mod layer and the user's small file, or the generated
        // reference returned as text.
        "config.list" | "config.reference" => Probe::Bounded,
        // The censuses: a read-only walk of the corpus, which is the command's own job. A
        // missing root is a stated skip; a present one is walked and reported.
        "corpus.manifest" | "verify.containers" | "verify.database" | "verify.saves"
        | "verify.maps" | "verify.assets" | "verify.vfs" | "verify.textures" | "verify.lua"
        | "verify.luac" => Probe::Census,
        // Converters, packers and harnesses: a parameterless probe must answer at once.
        "assets.hdmesh" | "assets.convert" | "assets.repair" | "assets.audio" | "face.convert"
        | "face.insert" | "pack.build" | "pack.measure" | "perf.run" | "parity.run"
        | "skirmish.run" | "campaign.walk" | "campaign.sweep" | "campaign.inspect"
        | "walk.encode" | "mods.list" | "mods.mount" | "mods.inspect" => Probe::Dry,
        // `pack.folder` and `pack.patch` name the folder or the archive they work on, so the
        // registry refuses a parameterless call first (the hrt24 command's class was missing).
        "pack.folder" | "pack.patch" | "pack.hrt" | "pack.list" | "pack.verify"
        | "pack.extract" | "pack.add" | "pack.remove" | "pack.export-zip" | "pack.from-zip" => {
            Probe::Needs
        }
        // The multiplayer harnesses (brief P1/P7): a parameterless `mp.run` / `mp.udp` refuses
        // (it would play whole games); `mp.peer` needs its player and peers; the 2v2 map list
        // reads the install's two multiplayer map folders.
        "mp.run" | "mp.udp" => Probe::Dry,
        "mp.peer" => Probe::Needs,
        "mp.seats2v2" => Probe::Census,
        // The live playtest front (`crate::play`): `play.start` with nothing to start refuses,
        // `play.list` reads the session folders; the rest require a `session` id.
        "play.start" => Probe::Dry,
        "play.list" => Probe::Bounded,
        "play.step" | "play.read" | "play.capture" | "play.report" | "play.stop" => Probe::Needs,
        // The session's own commands: an empty session refuses, a flat world is built.
        "game.world.create"
        | "game.figure.spawn"
        | "game.figure.list"
        | "game.figure.inspect"
        | "game.order.walk"
        | "game.step"
        | "game.state" => Probe::Bounded,
        // Rendering, UI and review: the session has no world, so the handler refuses.
        "render.capture" | "ui.run" | "ui.panel" | "review.sheet" => Probe::Dry,
        // Audio and video: the cue / stream is a required parameter, or the install has no file.
        "audio.play" | "audio.capture" | "video.transcode" | "video.extract" | "video.decode"
        | "video.play" | "video.cue" => Probe::Needs,
        // `lua.migrate` and `face.lipsync` name a required input; the registry refuses first.
        // `face.template_pack` requires `out` (it writes a file; a parameterless call refuses).
        "lua.migrate" | "lua.decompile" | "face.lipsync" | "face.template_pack" => Probe::Needs,
        // A package check needs the package it checks (`verify.package`).
        "verify.package" => Probe::Needs,
        // MODREPO (mods.repo.*): the repository commands. Those with a required input
        // are refused by the registry first; keygen and recover do one bounded file
        // operation; the rest answer at once from an empty trust store.
        "mods.repo.sign"
        | "mods.repo.verify"
        | "mods.repo.release-json"
        | "mods.repo.index-check"
        | "mods.repo.index-build"
        | "mods.repo.index-sign"
        | "mods.repo.root-new"
        | "mods.repo.root-sign"
        | "mods.repo.root-verify"
        | "mods.repo.repo-add"
        | "mods.repo.repo-remove"
        | "mods.repo.install"
        | "mods.repo.remove"
        | "mods.repo.rollback"
        | "mods.repo.pin"
        | "mods.repo.bundle-export"
        | "mods.repo.bundle-import"
        | "mods.repo.originals-hashlist" => Probe::Needs,
        "mods.repo.keygen" | "mods.repo.recover" => Probe::Bounded,
        "mods.repo.refresh"
        | "mods.repo.search"
        | "mods.repo.update"
        | "mods.repo.repo-list"
        | "mods.repo.gc"
        | "mods.repo.handover-show"
        | "mods.repo.handover-apply" => Probe::Dry,
        _ => return None,
    };
    Some(class)
}

/// The time a probe of this class may take, in milliseconds, for a caller that runs the class's
/// own work (a census's tests, the gate). The **front** probe (`apps/sfkit/tests/fronts.rs`) gives
/// every command the empty scratch corpus and holds all of them to [`PROBE_BUDGET_MS`].
pub fn budget_ms(class: Probe) -> u128 {
    match class {
        Probe::Census => CENSUS_BUDGET_MS,
        Probe::Dry | Probe::Bounded | Probe::Needs => PROBE_BUDGET_MS,
    }
}

/// Every command whose parameterless probe is unclassified, in registry order.
pub fn unclassified() -> Vec<&'static str> {
    commands::COMMANDS
        .iter()
        .filter(|c| probe_class_of(c).is_none())
        .map(|c| c.id)
        .collect()
}

/// Whether a command that needs parameters is one the registry refuses for a missing `required`
/// key, which is the only reason [`Probe::Needs`] is honest.
pub fn requires_a_parameter(spec: &CommandSpec) -> bool {
    commands::params_schema(spec)
        .get("required")
        .and_then(|r| r.as_array())
        .map(|r| !r.is_empty())
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    #[test]
    fn every_registry_command_is_classified() {
        assert_eq!(unclassified(), Vec::<&str>::new());
    }

    #[test]
    fn a_needs_probe_is_one_the_registry_refuses() {
        for spec in commands::COMMANDS {
            if probe_class_of(spec) == Some(Probe::Needs) {
                assert!(
                    requires_a_parameter(spec),
                    "'{}' is classified Needs but its schema requires nothing",
                    spec.id
                );
            }
        }
    }

    /// The budget a probe is held to, on every front.
    #[test]
    fn the_budget_follows_the_class() {
        for spec in commands::COMMANDS {
            let budget = budget_ms(probe_class_of(spec).expect("classified"));
            match probe_class_of(spec) {
                Some(Probe::Census) => assert_eq!(budget, CENSUS_BUDGET_MS, "{}", spec.id),
                Some(_) => assert_eq!(budget, PROBE_BUDGET_MS, "{}", spec.id),
                None => panic!("{} is unclassified", spec.id),
            }
        }
    }
}
