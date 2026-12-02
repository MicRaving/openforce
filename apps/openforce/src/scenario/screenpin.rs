// SPDX-License-Identifier: GPL-3.0-or-later
//! What a scenario run (and only a scenario run) draws in place of what differs from machine to
//! machine or commit to commit, so a capture can be a golden reference and holds nothing of the
//! player's: the main menu's version line without the build hash, documentation addresses in the
//! multiplayer lobby and a fixed player name. The scenario driver sets [`ENV`]; a player's run
//! never does, and a child game a scenario starts inherits it.

/// Set to `1` by the scenario driver.
pub const ENV: &str = "OPENFORCE_SCENARIO_PIN";

/// Whether this process draws the pinned texts.
pub fn pinned() -> bool {
    std::env::var_os(ENV).is_some_and(|v| v == "1")
}

/// The main menu's version line: the version and the build's git stamp, or the fixed words.
pub fn version_label(pinned: bool, version: &str, git: &str) -> String {
    if pinned {
        "openforce scenario".to_string()
    } else {
        format!("openforce {version} ({git})")
    }
}

/// The join addresses the host's lobby shows: the machine's own, or the documentation ones
/// (RFC 5737 `192.0.2.1`, RFC 3849 `2001:db8::1`) on the same port.
pub fn shown_addresses(pinned: bool, real: &[String], port: u16) -> Vec<String> {
    if pinned {
        vec![format!("192.0.2.1:{port}"), format!("[2001:db8::1]:{port}")]
    } else {
        real.to_vec()
    }
}

/// The player name of a lobby with none configured: the machine's user name, or `player` in a
/// pinned run.
pub fn machine_user(pinned: bool, user: Option<String>) -> String {
    user.filter(|_| !pinned)
        .unwrap_or_else(|| "player".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pinned run shows no commit hash, no address and no user name of the machine; a
    /// player's run shows its own.
    #[test]
    fn a_pinned_run_shows_nothing_of_the_machine_and_a_players_run_its_own() {
        assert_eq!(
            version_label(true, "0.2.1", "abc+dirty"),
            "openforce scenario"
        );
        assert_eq!(
            version_label(false, "0.2.1", "abc"),
            "openforce 0.2.1 (abc)"
        );
        let real = vec!["192.168.7.9:25417".to_string()];
        assert_eq!(
            shown_addresses(true, &real, 25417),
            ["192.0.2.1:25417", "[2001:db8::1]:25417"]
        );
        assert_eq!(shown_addresses(false, &real, 25417), real);
        assert_eq!(machine_user(true, Some("someone".into())), "player");
        assert_eq!(machine_user(false, Some("someone".into())), "someone");
        assert_eq!(machine_user(false, None), "player");
    }
}
