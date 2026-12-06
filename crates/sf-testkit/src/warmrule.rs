// SPDX-License-Identifier: GPL-3.0-or-later
//! Which scenario can share a warm game process (the warm runner, `docs/TESTING.md` "Warm runner").
//!
//! A warm process plays many scenarios one after another, resetting the world before each. That
//! only works for a scenario that **starts from the world the run has loaded** and leaves nothing
//! behind: every scenario starts with the loaded map at the default hero and settings, so the
//! reset is the world's snapshot, not a reload.
//!
//! The rule lives with the scenario grammar (`sf-testkit`, layer 1) so the runner that plans the
//! batches (`xtask`) and the game that plays them read the same answer: the game refuses a
//! scenario the planner marked warm when it turns out to start its own world, instead of playing
//! it on the previous one's leftovers.
//!
//! A scenario is **cold** (its own process) when:
//!
//! | line | why a world cannot follow it |
//! |---|---|
//! | `set map PATH` | it starts another map: its ground, its scripts, its figures |
//! | `set tutorial on` | the prologue map and its template hero, not Greyfell |
//! | `set intro on` | the opening movie, the menu and the creation screen |
//! | `set config FILE` | the player's graphics rows are applied at the boot, not to a loaded world |
//! | `set save_fixture DIR` | its save list is a fixture of other saves |
//! | `set hdtextures`/`hdmodels` | a material the world was built with |
//! | `set mp_*` | a lobby, its seats and its peers |
//! | `load NAME` | a save replaces the world (the same-map quickload included) |
//! | `set map PATH` mid-run | the same, from a step |
//!
//! Everything else - a `quicksave`, a fixture that only changes figures (`setup ...`), a camera or
//! a clock step, a capture - is content a reset can take away again, so it may be warm.
//!
//! A name on the runner's own `warm: off` list stays cold for its own reason (a scenario that
//! differs warm and cannot be fixed by a proper reset, `docs/TESTING.md`).

/// Why a scenario cannot share a warm process.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cold {
    /// It starts its own map (`set map`) or the prologue (`set tutorial on`).
    OwnMap,
    /// It needs the opening movie, the menu or the creation screen (`set intro on`).
    Intro,
    /// Its graphics rows come from a settings file applied at the boot (`set config`).
    Config,
    /// Its save lists come from a fixture (`set save_fixture`).
    SaveFixture,
    /// It reads the HD texture/model setting forced for the run.
    HdMaterial,
    /// It is a multiplayer session (`set mp_*`).
    Multiplayer,
    /// A step replaces the world (`load NAME`).
    Load,
    /// The runner's own list says warm is off for it (`warm: off`, docs/TESTING.md).
    ListedOff,
}

impl Cold {
    /// The reason, as the runner reports it.
    pub fn why(self) -> &'static str {
        match self {
            Cold::OwnMap => "it starts its own map or the prologue",
            Cold::Intro => "it plays the opening movie and the menu",
            Cold::Config => "its settings file is applied at the boot",
            Cold::SaveFixture => "its save list is a fixture",
            Cold::HdMaterial => "it forces the HD texture or model setting",
            Cold::Multiplayer => "it is a multiplayer session",
            Cold::Load => "a step loads a save over the world",
            Cold::ListedOff => "it is listed warm: off",
        }
    }
}

/// Whether the scenario text can share a warm process, and why not.
///
/// `listed_off` is the runner's own `warm: off` list (`docs/TESTING.md`), empty for the game.
pub fn can_be_warm(text: &str, listed_off: bool) -> Result<(), Cold> {
    if listed_off {
        return Err(Cold::ListedOff);
    }
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut words = line.split_whitespace();
        match (words.next(), words.next()) {
            (Some("set"), Some(key)) => {
                let cold = match key {
                    "map" | "tutorial" => Some(Cold::OwnMap),
                    "intro" => Some(Cold::Intro),
                    "config" => Some(Cold::Config),
                    "save_fixture" => Some(Cold::SaveFixture),
                    "hdtextures" | "hdmodels" => Some(Cold::HdMaterial),
                    key if key.starts_with("mp_") => Some(Cold::Multiplayer),
                    _ => None,
                };
                if let Some(cold) = cold {
                    return Err(cold);
                }
            }
            (Some("load"), Some(_)) => return Err(Cold::Load),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_greyfell_scenario_can_be_warm() {
        let text = "set covers sim,ui\nset window 1280 720\nset autostart on\nset speed 6\n\
                    wait_until cutscene == true within 120s\ncapture a\nquicksave\nload quick\n";
        // A `load quick` is a step that replaces the world: cold, although nothing else is.
        assert_eq!(can_be_warm(text, false), Err(Cold::Load));
        let plain = "set covers sim\nset autostart on\nsetup hero_at 190 297\ncapture a\n";
        assert_eq!(can_be_warm(plain, false), Ok(()));
    }

    #[test]
    fn every_world_replacing_setting_is_cold() {
        for (line, want) in [
            ("set map map/Test.map", Cold::OwnMap),
            ("set tutorial on", Cold::OwnMap),
            ("set intro on", Cold::Intro),
            ("set config target/x.cfg", Cold::Config),
            (
                "set save_fixture target/scenario-saves/x",
                Cold::SaveFixture,
            ),
            ("set hdtextures on", Cold::HdMaterial),
            ("set hdmodels off", Cold::HdMaterial),
            ("set mp_host on", Cold::Multiplayer),
            ("set mp_join auto", Cold::Multiplayer),
        ] {
            assert_eq!(can_be_warm(line, false), Err(want), "{line}");
        }
    }

    /// Comments and blank lines say nothing; a `set` line's value is what counts, not its word.
    #[test]
    fn comments_and_other_settings_do_not_make_a_scenario_cold() {
        let text = "# set map map/x.map is a comment\n\n  set hour 22\nset wallclock on\n\
                    set daylight on\nset art off\n";
        assert_eq!(can_be_warm(text, false), Ok(()));
        assert_eq!(
            can_be_warm("set autostart on\n", true),
            Err(Cold::ListedOff)
        );
    }
}
