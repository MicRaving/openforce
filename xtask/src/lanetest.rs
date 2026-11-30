// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask lane-test` - the lane's test guard (round 25, tests25).
//!
//! A lane worktree runs only its own evidence (`AGENTS.md` section 4, "Test once, at the end"):
//! the test binary that holds the changed tests (`--lib` or one cited `--test`), not the
//! workspace and not the openforce package's whole set of test binaries (its bin suite alone is
//! 40+ minutes, and every lane that pays it blocks the machine). The scenario harness refuses a
//! full suite from a lane the same way (`xtask/src/scenarios.rs`, "a lane plays only its own
//! scenarios"); this verb is the test-side twin, and it holds the build slot for the command so a
//! lane writes one verb instead of two.
//!
//! The guard applies only inside `.claude/worktrees/<lane>`; the lead on `main` runs the workspace
//! suite. `OPENFORCE_FULL_SUITE=1` overrides, exactly like the scenario guard's escape hatch.

use std::path::Path;

use crate::{buildslot, scenarios};

/// Why a `cargo test` argument list is refused from a lane worktree, or `None` when it names a
/// lane's own evidence (`cargo xtask lane-test -- <the arguments after `cargo test`>`).
pub fn refusal(args: &[String]) -> Option<String> {
    let has = |flag: &str| args.iter().any(|a| a == flag);
    if has("--workspace")
        || has("--all")
        || has("--all-targets")
        || has("--tests")
        || has("--bins")
        || has("--benches")
        || has("--examples")
    {
        return Some(
            "the workspace suite is the lead's; name a package and one test binary (`-p <crate> \
             --lib <filter>`, or `-p <crate> --test <bin> <filter>`)"
                .into(),
        );
    }
    let packages = packages(args);
    let one_target = has("--lib") || has("--test") || has("--bin");
    if packages.is_empty() {
        return Some(
            "name the package you changed (`-p <crate>`): a bare `cargo test` in the workspace \
             root tests every member"
                .into(),
        );
    }
    if packages.iter().any(|p| p == "openforce") && !one_target {
        return Some(
            "the openforce suite is the lead's (its bin suite is 40+ minutes); name one binary: \
             `--lib <filter>` or `--test all <filter>`"
                .into(),
        );
    }
    None
}

/// The packages a cargo-test argument list selects: `-p X`, `-pX`, `--package X`,
/// `--package=X`.
fn packages(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        if let Some(rest) = arg.strip_prefix("--package=") {
            out.push(rest.to_string());
        } else if arg == "--package" || arg == "-p" {
            if let Some(next) = it.next() {
                out.push(next.clone());
            }
        } else if let Some(rest) = arg.strip_prefix("-p") {
            // `-p<name>` / `-p=<name>`; `--profile`, `--package=…` and the other long flags are
            // taken above, so a `--` prefix never carries a package here.
            if !arg.starts_with("--") && !rest.is_empty() {
                out.push(rest.trim_start_matches('=').to_string());
            }
        }
    }
    out
}

/// `cargo xtask lane-test -- <args...>`: refuse a lane's whole-suite run, else run
/// `cargo test <args>` inside a build slot.
pub fn run(root: &Path, args: &[String]) -> i32 {
    if scenarios::in_lane_worktree(root) {
        if let Some(why) = refusal(args) {
            if std::env::var_os("OPENFORCE_FULL_SUITE").is_none() {
                println!(
                    "[lane-test] FAIL a lane runs only its own evidence: {why}. The full suite \
                     and the gate belong to the lead on main (AGENTS 4); set \
                     OPENFORCE_FULL_SUITE=1 to override."
                );
                return 1;
            }
        }
    }
    let mut command = vec!["cargo".to_string(), "test".to_string()];
    command.extend(args.iter().cloned());
    buildslot::run(root, &command)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn a_lane_cannot_run_the_workspace_suite() {
        assert!(refusal(&args(&["--workspace"])).is_some());
        assert!(refusal(&args(&["--all"])).is_some());
        assert!(refusal(&args(&["-p", "sf-ui", "--all-targets"])).is_some());
        assert!(refusal(&args(&["-p", "openforce", "--tests"])).is_some());
    }

    #[test]
    fn the_openforce_suite_needs_one_named_binary() {
        assert!(refusal(&args(&["-p", "openforce"])).is_some());
        assert!(refusal(&args(&["--package", "openforce"])).is_some());
        assert!(refusal(&args(&["--package=openforce"])).is_some());
        assert!(refusal(&args(&["-p", "openforce", "--lib", "picking"])).is_none());
        assert!(refusal(&args(&["-p", "openforce", "--test", "all", "script::"])).is_none());
        assert!(refusal(&args(&["-popenforce", "--test", "all"])).is_none());
    }

    #[test]
    fn a_named_crate_and_binary_is_the_lane_s_evidence() {
        assert!(refusal(&args(&["-p", "sf-ui", "--lib"])).is_none());
        assert!(refusal(&args(&["-p", "sf-ui", "--test", "all", "charwin::"])).is_none());
        assert!(refusal(&args(&["-p", "sf-game", "--lib", "changeunit_"])).is_none());
        assert!(
            refusal(&args(&["-p", "sf-ui", "--profile", "dev", "--lib"])).is_none(),
            "--profile is no package selection"
        );
    }

    #[test]
    fn a_bare_run_tests_the_whole_workspace() {
        assert!(refusal(&[]).is_some());
        assert!(refusal(&args(&["--lib"])).is_some());
        assert!(refusal(&args(&["picking"])).is_some());
    }

    #[test]
    fn the_package_spellings_are_read() {
        assert_eq!(packages(&args(&["-p", "sf-ui"])), vec!["sf-ui".to_string()]);
        assert_eq!(packages(&args(&["-psf-ui"])), vec!["sf-ui".to_string()]);
        assert_eq!(
            packages(&args(&["--package", "sf-game", "-p", "sf-ui"])),
            vec!["sf-game".to_string(), "sf-ui".to_string()]
        );
        assert_eq!(
            packages(&args(&["--package=openforce"])),
            vec!["openforce".to_string()]
        );
        assert!(packages(&args(&["--profile", "dev"])).is_empty());
    }
}
