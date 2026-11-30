// SPDX-License-Identifier: GPL-3.0-or-later
//! The in-game console's intake of script messages (owner item, round 70).
//!
//! The script host reports every failed Lua call as one block: the place (`file:line`), what was
//! running (the NPC's state machine, the event, the SFSF handler), the host call that refused its
//! arguments and the traceback (`crates/sf-scriptapi/src/faults.rs`). One line is not enough for
//! that, and the whole block is too long for the HUD's one-line notice, so the block goes to the
//! console the game was started from and the notice keeps its headline: a player sees that a
//! script failed, a reader of the console sees where and why.
//!
//! Only a **first occurrence** reaches the HUD: a failure that keeps happening is counted by the
//! report, and its summary is console-only, so a persistent failure does not rewrite the
//! player's notice every few seconds (scripts-r70 review).
//!
//! The block is also in the script host's log (`ScriptApi::log`), which is the log the existing
//! script report and the corpus tests read. The game binary has no log file of its own today;
//! when it gets one, this is the single place that writes it.

use sf_scriptapi::ScriptApi;

/// The headline of a console block: its first line, which names the place and the error.
pub fn headline(message: &str) -> &str {
    message.lines().next().unwrap_or("")
}

/// The lines to write for one block: the headline, then its context and traceback (which the
/// report already indents by two spaces).
pub fn block_lines(message: &str) -> Vec<&str> {
    message.lines().collect()
}

/// Write one block to the console (the terminal the game was started from): one prefixed line
/// per block line. The report already indents a continuation line by two spaces.
pub fn write(message: &str) {
    for line in block_lines(message) {
        eprintln!("spellforce: {line}");
    }
}

/// Take the failures the script host recorded since the last call, write them, and answer the
/// headline of the newest **first occurrence**: what the HUD's notice line shows. A summary of
/// repeats is written to the console only.
pub fn drain(script: &mut ScriptApi, tick: u64) -> Option<String> {
    let mut newest = None;
    for message in script.take_faults() {
        write(&message.text);
        // The session's error ledger (`crate::ledger`, PLAYTEST-005).
        crate::ledger::lua_fault(&message.text, message.repeat, tick);
        if !message.repeat {
            newest = Some(headline(&message.text).to_string());
        }
    }
    newest
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    const BLOCK: &str = "lua error: script/p7/n2494.lua:112: attempt to index a nil value\n  \
                         while running the state machine of NPC 2494\n  \
                         traceback: OnDeath at script/p7/n2494.lua:112";

    #[test]
    fn the_headline_is_the_place_and_the_error() {
        assert_eq!(
            headline(BLOCK),
            "lua error: script/p7/n2494.lua:112: attempt to index a nil value"
        );
        assert_eq!(headline(""), "");
    }

    #[test]
    fn a_block_is_written_as_its_own_lines() {
        let lines = block_lines(BLOCK);
        assert_eq!(lines.len(), 3, "{lines:?}");
        let mut it = lines.iter();
        assert!(
            it.next().is_some_and(|l| l.starts_with("lua error: ")),
            "{lines:?}"
        );
        assert!(
            it.next().is_some_and(|l| l.starts_with("  while running")),
            "the report's own indent is kept: {lines:?}"
        );
        assert!(
            it.next().is_some_and(|l| l.starts_with("  traceback: ")),
            "{lines:?}"
        );
    }
}
