// SPDX-License-Identifier: GPL-3.0-or-later

//! `cargo xtask ci`: fmt, clippy, the tests, the source scans and the corpus check.
//!
//! The tests are the expensive part and they ran one `cargo test --workspace` invocation, one
//! binary after another (105 min of the 105-130 min a batch's CI took; `target/speedplan30/
//! REPORT.md` §1.4). Two changes (`speedplan30` §2 F, owner decision 2026-12-06):
//!
//! - **Three lanes.** The full workspace's tests are split into the game's own package
//!   (`-p openforce`), the four big shared crates (`-p sf-scriptapi -p sf-render -p sf-game
//!   -p sf-io`) and everything else, and the three cargo invocations run at once with
//!   `RUST_TEST_THREADS` split so their sum stays at the machine's thread count.
//! - **One shared build.** `cargo test --workspace --no-run` builds every test executable first;
//!   the three lanes then only run. A build is serial anyway (cargo holds one build-directory
//!   lock), so three lanes would merely queue for it; building once keeps the build log in one
//!   place and stops a lane from starting on half-built deps.
//!
//! The split's thread shares are halves, not thirds: the `openforce` binary's suite reaches only
//! about 6 of 12 threads (9 579 summed test seconds in 1 567 s of wall time, `docs/TESTING.md`
//! "Cargo test speed"), so half the machine serves it as well as all of it while the other half
//! shortens the two lanes it was waiting on. A `--changed` run keeps one invocation (its package
//! list is the change's closure and usually holds one or two crates) through the same lane
//! machinery, so it gets the same one retry.
//!
//! A failed test binary whose every failed test is on the quarantine list (`quarantine.rs`) is
//! re-run once with those tests filtered; that module holds the list and the reason per entry.

use crate::quarantine;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use super::{
    cargo, corpus_json, fmt_check, heavy, kb, report, rust_root, source_scans,
    workspace_package_names,
};

/// `packages`: `None` tests the whole workspace; `Some(list)` only those packages (the packages a
/// change touched and everything that depends on them, `relevance::test_packages`); an empty list
/// tests nothing. Format, lints and the source scans always cover the whole tree: they are cheap.
pub fn run(packages: Option<&[String]>) -> i32 {
    println!("[ci] root {}", rust_root().display());
    // The source scans read files only; they run beside the cargo steps (they hold no cargo
    // lock) and their lines are printed at the end, where they always were.
    let scans = std::thread::spawn(|| {
        let mut lines = Vec::new();
        let ok = source_scans(&mut lines);
        (ok, lines)
    });
    let fmt_ok = fmt_check(&rust_root());
    report("fmt", if fmt_ok { "ok" } else { "failed" }, fmt_ok);
    if !fmt_ok {
        println!("[ci] FAIL at `cargo fmt --check`");
        return 1;
    }
    let clippy: Vec<&str> = vec![
        "clippy",
        "--workspace",
        "--all-targets",
        "--",
        "-D",
        "warnings",
    ];
    let ok = cargo(&clippy);
    report("clippy", if ok { "ok" } else { "failed" }, ok);
    if !ok {
        println!("[ci] FAIL at `cargo {}`", clippy.join(" "));
        return 1;
    }
    let ok = tests(packages);
    if !ok {
        println!("[ci] FAIL at the test step");
        return 1;
    }
    let (mut ok, lines) = scans.join().unwrap_or_else(|_| {
        (
            false,
            vec!["[scans] FAIL a source scan panicked".to_string()],
        )
    });
    for line in lines {
        println!("{line}");
    }
    let kb_ok = kb::check(&rust_root());
    ok &= kb_ok;
    let json = corpus_json();
    if let Err(e) = sf_testkit::manifest::require_present(&json) {
        println!("[corpus] SKIPPED-NOT-REQUIRED ({e})");
    } else {
        println!("[corpus] OK both roots present");
    }
    for line in heavy::ci_notice() {
        println!("{line}");
    }
    if ok {
        println!("[ci] OK (heavy tests not run)");
        0
    } else {
        println!("[ci] FAIL");
        1
    }
}

/// The test step: three lanes for the full workspace, one lane for a narrowed package list (the
/// same path, so a load-flaky failure gets its one retry there too).
fn tests(packages: Option<&[String]>) -> bool {
    if packages.is_some_and(<[String]>::is_empty) {
        println!("[test] SKIPPED no package is affected by the change");
        return true;
    }
    let root = rust_root();
    let dir = log_dir(&root);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        println!("[test] FAIL cannot make {}: {e}", dir.display());
        return false;
    }
    let threads = std::thread::available_parallelism()
        .map(std::num::NonZeroUsize::get)
        .unwrap_or(12);
    let (mut lanes, shared_build) = match packages {
        // `--changed`: one invocation over the change's closure, as before. Splitting it adds no
        // parallelism (one or two crates) and it must not pay the whole workspace's build.
        Some(list) => (vec![package_lane(list, threads)], false),
        None => {
            let shares = thread_shares(threads);
            if shares[1] == 0 {
                // Below nine threads (the public CI's four cores included): one invocation beats
                // three starved lanes (`thread_shares`).
                println!("[test] {threads} thread(s): one `cargo test --workspace --no-fail-fast`");
                (vec![workspace_lane(threads)], false)
            } else {
                match plan(&root, shares) {
                    Some(lanes) => (lanes, true),
                    None => {
                        // `cargo metadata` did not answer: fall back to the one workspace
                        // invocation rather than silently testing fewer packages.
                        println!(
                            "[test] the workspace package list is unavailable; one \
                             `cargo test --workspace`"
                        );
                        (vec![workspace_lane(threads)], false)
                    }
                }
            }
        }
    };
    if shared_build {
        // One shared build for the three lanes (the module comment says why).
        let build = cargo(&["test", "--workspace", "--no-run"]);
        report("build", if build { "ok" } else { "failed" }, build);
        if !build {
            println!("[test] FAIL the shared `cargo test --workspace --no-run` build failed");
            return false;
        }
    }
    start_lanes(&root, &dir, &mut lanes);
    let mut ok = true;
    while lanes.iter().any(|l| l.child.is_some()) {
        for lane in lanes.iter_mut() {
            let Some(child) = lane.child.as_mut() else {
                continue;
            };
            match child.try_wait() {
                Ok(Some(status)) => {
                    lane.status = Some(status.success());
                    lane.child = None;
                    lane.finished = Some(Instant::now());
                    println!(
                        "[test] lane {} ({}) done in {:.1} min",
                        lane.number,
                        lane.label,
                        lane.minutes()
                    );
                }
                Ok(None) => {}
                Err(e) => {
                    println!("[test] lane {} ({}) lost: {e}", lane.number, lane.label);
                    lane.status = Some(false);
                    lane.child = None;
                    lane.finished = Some(Instant::now());
                }
            }
        }
        if lanes.iter().any(|l| l.child.is_some()) {
            std::thread::sleep(Duration::from_secs(5));
        }
    }
    for lane in &lanes {
        ok &= finish_lane(lane);
    }
    let summary = format!(
        "{} invocation(s), {:.1} min of test wall time",
        lanes.len(),
        lanes.iter().map(Lane::minutes).fold(0.0, f64::max)
    );
    report("test", &summary, ok);
    ok
}

/// One `cargo test` invocation: its package selection and the thread share it runs with.
struct Lane {
    number: usize,
    label: String,
    /// A short name for the log file (`ci-test-1-openforce.log`).
    slug: &'static str,
    /// The arguments after `cargo` (`test -p … --no-fail-fast`).
    args: Vec<String>,
    threads: usize,
    log: PathBuf,
    child: Option<Child>,
    /// Set when the lane's process is gone: whether it exited 0.
    status: Option<bool>,
    started: Instant,
    finished: Option<Instant>,
}

impl Lane {
    /// Wall minutes the lane ran: until it exited, or until now while it runs.
    fn minutes(&self) -> f64 {
        self.finished
            .unwrap_or_else(Instant::now)
            .duration_since(self.started)
            .as_secs_f64()
            / 60.0
    }
}

/// A lane testing one package list (`-p a -p b …`).
fn package_lane(packages: &[String], threads: usize) -> Lane {
    let mut args: Vec<String> = vec!["test".into()];
    for p in packages {
        args.push("-p".into());
        args.push(p.clone());
    }
    args.push("--no-fail-fast".into());
    Lane {
        number: 1,
        label: format!("-p {}", packages.join(" -p ")),
        slug: "changed",
        args,
        threads,
        log: PathBuf::new(), // `start_lanes` fills it, because it knows the log folder
        child: None,
        status: None,
        started: Instant::now(),
        finished: None,
    }
}

/// A lane testing the whole workspace in one invocation (too few threads to split, or no package
/// list from `cargo metadata`).
fn workspace_lane(threads: usize) -> Lane {
    Lane {
        number: 1,
        label: "-p (the whole workspace)".to_string(),
        slug: "workspace",
        args: vec!["test".into(), "--workspace".into(), "--no-fail-fast".into()],
        threads,
        log: PathBuf::new(),
        child: None,
        status: None,
        started: Instant::now(),
        finished: None,
    }
}

/// The three lanes of a full workspace run, in the order the brief names them. `None` when the
/// workspace's package list cannot be read.
fn plan(root: &Path, shares: [usize; 3]) -> Option<Vec<Lane>> {
    let all = workspace_package_names(root)?;
    let first = vec!["openforce".to_string()];
    let second: Vec<String> = ["sf-scriptapi", "sf-render", "sf-game", "sf-io"]
        .iter()
        .map(|p| (*p).to_string())
        .collect();
    let third: Vec<String> = all
        .iter()
        .filter(|p| !first.contains(p) && !second.contains(p))
        .cloned()
        .collect();
    let groups: [(&str, &str, &[String]); 3] = [
        ("-p openforce", "openforce", &first),
        (
            "-p sf-scriptapi -p sf-render -p sf-game -p sf-io",
            "shared",
            &second,
        ),
        ("the rest of the workspace", "rest", &third),
    ];
    let mut lanes = Vec::new();
    for ((label, slug, packages), threads) in groups.into_iter().zip(shares) {
        if packages.is_empty() {
            continue;
        }
        let number = lanes.len() + 1;
        let mut lane = package_lane(packages, threads);
        lane.number = number;
        lane.label = label.to_string();
        lane.slug = slug;
        lanes.push(lane);
    }
    Some(lanes)
}

/// How many test threads each lane gets, summing to `n` (the machine's thread count). The
/// `openforce` lane takes half (its suite reaches ~6 of 12 threads on its own, `docs/TESTING.md`
/// "Cargo test speed"), the other two quarters. Below nine threads there is no split
/// (`[n, 0, 0]`): three lanes need three threads each to beat one binary's own parallelism, and
/// the `openforce` lane alone needs five or six for its ceiling - a smaller machine, the public
/// Linux CI's four cores included, runs today's single `cargo test --workspace`.
fn thread_shares(n: usize) -> [usize; 3] {
    if n < 9 {
        return [n.max(1), 0, 0];
    }
    let first = (n / 2).max(1);
    let rest = n - first;
    let second = (rest / 2).max(1);
    let third = n.saturating_sub(first + second).max(1);
    [first, second, third]
}

/// Where the lanes' logs go: the target dir the build went to, which is where a reader looks for
/// the run's other evidence.
fn log_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"))
}

fn start_lanes(root: &Path, dir: &Path, lanes: &mut [Lane]) {
    // Lanes that run beside each other must share the machine's threads for their builds too;
    // a single lane keeps the job count the caller set.
    let nested = lanes.len() > 1;
    for lane in lanes.iter_mut() {
        lane.log = dir.join(format!("ci-test-{}-{}.log", lane.number, lane.slug));
        let args: Vec<&str> = lane.args.iter().map(String::as_str).collect();
        // The lane's thread share goes through the test harness (whose default is the whole
        // machine) and, when lanes run beside each other, the build jobs too (a lane must not
        // compile alone at the shared job count).
        let threads = lane.threads.to_string();
        println!(
            "[test] lane {}: cargo {} ({threads} thread(s), log {})",
            lane.number,
            args.join(" "),
            lane.log.display()
        );
        let (out, err) = match std::fs::File::create(&lane.log) {
            Ok(file) => match file.try_clone() {
                // Both ends share one file description, so the streams append one after another.
                Ok(copy) => (Stdio::from(copy), Stdio::from(file)),
                Err(_) => (Stdio::inherit(), Stdio::inherit()),
            },
            Err(e) => {
                println!(
                    "[test] lane {}: cannot write {}: {e}",
                    lane.number,
                    lane.log.display()
                );
                lane.status = Some(false);
                continue;
            }
        };
        lane.started = Instant::now();
        let mut command = Command::new("cargo");
        command
            .args(&args)
            .current_dir(root)
            .env("RUST_TEST_THREADS", &threads)
            .stdin(Stdio::null())
            .stdout(out)
            .stderr(err);
        if nested {
            command.env("CARGO_BUILD_JOBS", &threads);
        }
        lane.child = command.spawn().ok();
        if lane.child.is_none() {
            println!("[test] lane {}: cargo did not start", lane.number);
            lane.status = Some(false);
        }
    }
}

/// Print a lane's `test result:` lines, then decide whether it passes: a wholly-quarantined
/// failure is retried once; anything else fails the step exactly as before.
fn finish_lane(lane: &Lane) -> bool {
    finish_lane_with(lane, quarantine::TESTS, cargo)
}

/// [`finish_lane`] with the retry and the quarantine list as parameters, so a test can watch the
/// decision without spawning cargo and without depending on the live list.
fn finish_lane_with(
    lane: &Lane,
    tests: &[quarantine::TestEntry],
    mut retry: impl FnMut(&[&str]) -> bool,
) -> bool {
    let text = std::fs::read_to_string(&lane.log).unwrap_or_default();
    for line in text.lines().filter(|l| l.starts_with("test result:")) {
        println!("[test] lane {}: {line}", lane.number);
    }
    let exited_ok = lane.status.unwrap_or(false);
    if exited_ok && !text.contains("test result: FAILED") {
        return true;
    }
    let parsed = parse_test_log(&text);
    let targets = match retry_decision(&parsed, tests) {
        Ok(targets) => targets,
        Err(why) => {
            println!(
                "[test] lane {} FAIL (cargo exited {}) {why}",
                lane.number,
                if exited_ok { "0" } else { "non-zero" }
            );
            for line in parsed.unaccounted.iter().take(10) {
                println!("[test]     {line}");
            }
            for target in &parsed.failed {
                println!(
                    "[test]     cargo test {}: {}",
                    target.select.join(" "),
                    if target.tests.is_empty() {
                        "(the binary died without listing a test)".to_string()
                    } else {
                        target.tests.join(", ")
                    }
                );
            }
            for line in failure_details(&text) {
                println!("[test]     {line}");
            }
            println!("[test] lane {} log: {}", lane.number, lane.log.display());
            return false;
        }
    };
    // Every failed test is a known load-flaky one: one retry of that binary, filtered to them.
    let mut green = Vec::new();
    let mut red = Vec::new();
    for target in targets {
        let mut args: Vec<&str> = vec!["test"];
        args.extend(target.select.iter().map(String::as_str));
        args.extend(["--", "--exact"]);
        args.extend(target.tests.iter().map(String::as_str));
        println!(
            "[quarantine] known load-flaky failure; retrying once: cargo {}",
            args.join(" ")
        );
        if retry(&args) {
            green.push(target);
        } else {
            red.push(target);
        }
    }
    let green_tests: usize = green.iter().map(|t| t.tests.len()).sum();
    println!(
        "[quarantine] {green_tests} known load-flaky test(s) failed in lane {} and passed on \
         their one retry:",
        lane.number
    );
    for target in &green {
        for test in &target.tests {
            let reason = quarantine::test_is_quarantined_in(tests, test)
                .map(|e| format!("{} (since {})", e.reason, e.since))
                .unwrap_or_default();
            println!(
                "[quarantine]     cargo test {}: {test} - {reason}",
                target.select.join(" ")
            );
        }
    }
    if red.is_empty() {
        println!(
            "[quarantine] lane {} OK (only known load-flaky tests failed, green on retry)",
            lane.number
        );
        true
    } else {
        println!(
            "[quarantine] lane {} FAIL: still red after one retry:",
            lane.number
        );
        for target in &red {
            println!(
                "[quarantine]     cargo test {}: {}",
                target.select.join(" "),
                target.tests.join(", ")
            );
        }
        println!(
            "[quarantine] lane {} log: {}",
            lane.number,
            lane.log.display()
        );
        false
    }
}

/// One failed test binary in a `cargo test` log.
#[derive(Debug, Clone, PartialEq, Eq)]
struct FailedTarget {
    /// The `cargo test` arguments that select this binary, from cargo's own
    /// "error: test failed, to rerun pass `<…>`" line.
    select: Vec<String>,
    /// The test names cargo listed under its closing `failures:` block (empty when the binary
    /// died without a list, e.g. a crash).
    tests: Vec<String>,
}

/// What a `cargo test` log says about failure.
#[derive(Debug, Default, PartialEq, Eq)]
struct TestLog {
    failed: Vec<FailedTarget>,
    /// Failure lines the parser cannot attribute to a binary and a test list (a compile error, a
    /// crashed binary, a binary whose "to rerun pass" line is missing). Never retried.
    unaccounted: Vec<String>,
}

/// Parse the failure structure of one lane's `cargo test --no-fail-fast` output. Cargo's shape,
/// per failed binary:
///
/// ```text
/// failures:
///
/// ---- <test> stdout ----
/// <the panic>
///
/// failures:
///     <test>
///
/// test result: FAILED. …
/// error: test failed, to rerun pass `-p sf-net --test all`
/// ```
///
/// and, at the end, `error: N targets failed:` with one backticked selection per line, which is
/// the cross-check that every failed binary was attributed.
fn parse_test_log(text: &str) -> TestLog {
    let mut out = TestLog::default();
    let mut collecting: Option<Vec<String>> = None;
    let mut pending: Option<Vec<String>> = None;
    let mut failed_result = false;
    let mut declared: Vec<Vec<String>> = Vec::new();
    let mut in_target_list = false;
    for line in text.lines() {
        // The `failures:` name list (the second block of a failed binary).
        if line.trim_end() == "failures:" {
            collecting = Some(Vec::new());
            in_target_list = false;
            continue;
        }
        if let Some(names) = collecting.as_mut() {
            let trimmed = line.trim();
            if !trimmed.is_empty() && line.starts_with("    ") {
                names.push(trimmed.to_string());
                continue;
            }
            if trimmed.is_empty() {
                if !names.is_empty() {
                    pending = Some(std::mem::take(names));
                }
                collecting = None;
                continue;
            }
            // Not a name list (the detail header follows the first `failures:`): fall through.
            collecting = None;
        }
        // The final "N targets failed:" list.
        if line.starts_with("error:") && line.contains("targets failed") {
            in_target_list = true;
            continue;
        }
        if in_target_list {
            let trimmed = line.trim();
            if trimmed.len() >= 2 && trimmed.starts_with('`') && trimmed.ends_with('`') {
                let args: Vec<String> = trimmed[1..trimmed.len() - 1]
                    .split_whitespace()
                    .map(str::to_string)
                    .collect();
                if !args.is_empty() {
                    declared.push(args);
                }
                continue;
            }
            in_target_list = false;
        }
        if line.trim_start().starts_with("Running ") {
            // A new binary: a failure flag still set means the previous one ended without its
            // retry line (a crash).
            if failed_result {
                out.unaccounted
                    .push(format!("a binary ended without a test result: {line}"));
                failed_result = false;
                pending = None;
            }
            continue;
        }
        if line.starts_with("test result:") && line.contains("FAILED") {
            failed_result = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix("error: test failed, to rerun pass `") {
            if let Some(args) = rest.strip_suffix('`') {
                out.failed.push(FailedTarget {
                    select: args.split_whitespace().map(str::to_string).collect(),
                    tests: pending.take().unwrap_or_default(),
                });
                failed_result = false;
                continue;
            }
        }
        if line.starts_with("error: could not compile") || line.starts_with("error[E") {
            out.unaccounted.push(line.to_string());
        }
    }
    if failed_result {
        out.unaccounted
            .push("the log ends in a failed test result with no retry line".to_string());
    }
    // Cargo's own closing list must agree with what was parsed; a target it names but the parser
    // could not attribute fails the step instead of being retried.
    for select in declared {
        if !out.failed.iter().any(|f| f.select == select) {
            out.unaccounted.push(format!(
                "cargo named a failed target the parser did not see: {}",
                select.join(" ")
            ));
        }
    }
    out
}

/// The retry decision: `Ok` only when the log names at least one failed test binary and **every**
/// failed test in every one of them is on the quarantine list, so a wholly-quarantined failure
/// gets its one retry. `Err(why)` is a failure that fails the step as it always did; the message
/// goes on the console.
fn retry_decision<'a>(
    parsed: &'a TestLog,
    tests: &[quarantine::TestEntry],
) -> Result<&'a [FailedTarget], String> {
    if !parsed.unaccounted.is_empty() {
        return Err(format!(
            "{} failure line(s) that cannot be attributed to a test binary",
            parsed.unaccounted.len()
        ));
    }
    if parsed.failed.is_empty() {
        return Err("no failed test binary was parsed".to_string());
    }
    if let Some(target) = parsed.failed.iter().find(|f| f.tests.is_empty()) {
        return Err(format!(
            "cargo test {} failed without listing a test (a crash or a killed process)",
            target.select.join(" ")
        ));
    }
    if let Some(test) = parsed
        .failed
        .iter()
        .flat_map(|f| f.tests.iter())
        .find(|t| quarantine::test_is_quarantined_in(tests, t).is_none())
    {
        return Err(format!("`{test}` is not a known load-flaky test"));
    }
    Ok(&parsed.failed)
}

/// The panic sections of a failed `cargo test` log (`---- <test> stdout ----` up to the closing
/// name list), at most 60 lines, for the console when a failure is not retryable.
fn failure_details(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut inside = false;
    for line in text.lines() {
        if line.starts_with("---- ") {
            inside = true;
        } else if line.trim_end() == "failures:" {
            inside = false;
        } else if inside && !line.trim().is_empty() {
            out.push(line.to_string());
            if out.len() >= 60 {
                break;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The shape of a real `cargo test --no-fail-fast` log with one load-flaky failure (from
    /// `target/batch29/ci3.log`, the `sf-net` NAT flake).
    const ONE_FAILURE: &str = "\
     Running unittests src\\lib.rs (D:\\Rust\\target\\debug\\deps\\sf_net-abc.exe)

running 68 tests
test nat::another_probe ... ok
test nat::a_mapping_the_router_confirms_is_the_one_kept ... FAILED

failures:

---- nat::a_mapping_the_router_confirms_is_the_one_kept stdout ----

thread 'nat::a_mapping_the_router_confirms_is_the_one_kept' (24568) panicked at crates\\sf-net\\tests\\nat.rs:860:35:
the mapping is kept
note: run with `RUST_BACKTRACE=1` environment variable to display a backtrace


failures:
    nat::a_mapping_the_router_confirms_is_the_one_kept

test result: FAILED. 66 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 5.07s

error: test failed, to rerun pass `-p sf-net --test all`
     Running unittests src\\lib.rs (D:\\Rust\\target\\debug\\deps\\sf_pack-abc.exe)

running 36 tests
test result: ok. 36 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.31s

error: 1 targets failed:
    `-p sf-net --test all`
";

    /// A sample quarantine entry: the live list is empty once its flakes are fixed, so the
    /// retry decision tests hand their own list in, the way the production call passes `TESTS`.
    const SAMPLE_TESTS: &[quarantine::TestEntry] = &[quarantine::TestEntry {
        select: &["-p", "sf-net", "--test", "all"],
        test: "nat::a_mapping_the_router_confirms_is_the_one_kept",
        reason: "sample",
        since: "2026-12-04",
    }];

    #[test]
    fn a_quarantined_failure_is_parsed_with_its_selection_and_name() {
        let parsed = parse_test_log(ONE_FAILURE);
        assert_eq!(
            parsed.failed,
            vec![FailedTarget {
                select: vec!["-p".into(), "sf-net".into(), "--test".into(), "all".into()],
                tests: vec!["nat::a_mapping_the_router_confirms_is_the_one_kept".into()],
            }]
        );
        assert!(parsed.unaccounted.is_empty(), "{:?}", parsed.unaccounted);
        let target = parsed.failed.first().expect("one failed target");
        assert!(
            target
                .tests
                .iter()
                .all(|t| quarantine::test_is_quarantined_in(SAMPLE_TESTS, t).is_some()),
            "every parsed name is on the quarantine list"
        );
        // All quarantined: the step retries this one binary with those tests filtered.
        let targets =
            retry_decision(&parsed, SAMPLE_TESTS).expect("a wholly-quarantined failure is retried");
        assert_eq!(targets.len(), 1);
        assert_eq!(targets.first().map(|t| t.tests.len()), Some(1));
        assert_eq!(
            targets.first().map(|t| t.select.join(" ")),
            Some("-p sf-net --test all".to_string())
        );
    }

    #[test]
    fn a_real_failure_beside_a_quarantined_one_is_not_wholly_quarantined() {
        let two = ONE_FAILURE.replace(
            "failures:\n    nat::a_mapping_the_router_confirms_is_the_one_kept",
            "failures:\n    nat::a_mapping_the_router_confirms_is_the_one_kept\n    protocol::a_real_regression",
        );
        let parsed = parse_test_log(&two);
        assert_eq!(parsed.failed.len(), 1);
        let target = parsed.failed.first().expect("one failed target");
        assert_eq!(target.tests.len(), 2);
        assert!(
            target
                .tests
                .iter()
                .any(|t| quarantine::test_is_quarantined_in(SAMPLE_TESTS, t).is_none()),
            "one of the two is a real failure"
        );
        // One real failure beside a listed one: the step fails as today, no retry.
        assert!(retry_decision(&parsed, SAMPLE_TESTS).is_err());
    }

    /// A crashed binary has a `Running` line and an "error: test failed" but no test list: it must
    /// never be retried as if it were flaky.
    #[test]
    fn a_crashed_binary_is_never_wholly_quarantined() {
        let crashed = "\
     Running unittests src\\main.rs (D:\\Rust\\target\\debug\\deps\\editor-abc.exe)

running 1391 tests
error: test failed, to rerun pass `-p editor --bin editor`
";
        let parsed = parse_test_log(crashed);
        assert_eq!(parsed.failed.len(), 1);
        assert!(
            parsed
                .failed
                .first()
                .expect("one failed target")
                .tests
                .is_empty(),
            "a crash lists no test name"
        );
        assert!(
            retry_decision(&parsed, SAMPLE_TESTS).is_err(),
            "a crash is never retried"
        );
    }

    /// A compile error and a target cargo names but the parser did not see are both unaccounted.
    #[test]
    fn a_compile_error_and_an_unparsed_target_are_unaccounted() {
        let text = "\
error[E0425]: cannot find value `x` in this scope
error: 1 targets failed:
    `-p sf-game --test all`
";
        let parsed = parse_test_log(text);
        assert_eq!(parsed.failed.len(), 0);
        assert!(!parsed.unaccounted.is_empty());
        assert!(retry_decision(&parsed, SAMPLE_TESTS).is_err());
    }

    /// A green log has nothing to retry and nothing to fail.
    #[test]
    fn a_green_log_has_no_failure() {
        let parsed = parse_test_log("     Running unittests src\\lib.rs (x.exe)\n\nrunning 3 tests\ntest a ... ok\ntest result: ok. 3 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s\n");
        assert!(parsed.failed.is_empty());
        assert!(parsed.unaccounted.is_empty());
        assert!(retry_decision(&parsed, SAMPLE_TESTS).is_err());
    }

    /// A lane whose log holds one wholly-quarantined failure is retried once with exactly those
    /// tests filtered, and the step passes when the retry does; a real failure in the same log
    /// fails it without a retry, and a red retry fails it too.
    #[test]
    fn a_wholly_quarantined_lane_is_retried_once_and_a_real_failure_is_not() {
        let dir = std::env::temp_dir().join(format!("speedc-ci-retry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("a temp dir");
        let log = dir.join("lane.log");
        let lane = |text: &str| {
            std::fs::write(&log, text).expect("the lane log");
            Lane {
                number: 2,
                label: "test".into(),
                slug: "test",
                args: Vec::new(),
                threads: 1,
                log: log.clone(),
                child: None,
                status: Some(false),
                started: Instant::now(),
                finished: None,
            }
        };
        // All quarantined: one retry, and its command is the binary with the tests filtered.
        let mut tried: Vec<String> = Vec::new();
        assert!(finish_lane_with(&lane(ONE_FAILURE), SAMPLE_TESTS, |args| {
            tried.push(args.join(" "));
            true
        }));
        assert_eq!(
            tried,
            vec!["test -p sf-net --test all -- --exact nat::a_mapping_the_router_confirms_is_the_one_kept"],
            "one retry of the one binary, filtered to the quarantined test"
        );
        // The retry itself red: the step fails.
        assert!(!finish_lane_with(&lane(ONE_FAILURE), SAMPLE_TESTS, |_| {
            false
        }));
        // A real failure beside the quarantined one: no retry at all.
        let two = ONE_FAILURE.replace(
            "failures:\n    nat::a_mapping_the_router_confirms_is_the_one_kept",
            "failures:\n    nat::a_mapping_the_router_confirms_is_the_one_kept\n    protocol::a_real_regression",
        );
        let mut retried = false;
        assert!(!finish_lane_with(&lane(&two), SAMPLE_TESTS, |_| {
            retried = true;
            true
        }));
        assert!(!retried, "a real failure is never retried");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn thread_shares_fill_the_machine_and_leave_the_monster_half() {
        assert_eq!(thread_shares(12), [6, 3, 3]);
        assert_eq!(thread_shares(10), [5, 2, 3]);
        assert_eq!(thread_shares(9), [4, 2, 3]);
        assert_eq!(thread_shares(8), [8, 0, 0], "eight threads do not split");
        assert_eq!(
            thread_shares(4),
            [4, 0, 0],
            "the public CI's four cores do not split"
        );
        for n in 9..=64 {
            let shares = thread_shares(n);
            assert_eq!(shares.iter().sum::<usize>(), n, "n={n}: {shares:?}");
            assert!(shares.iter().all(|s| *s >= 1), "n={n}: {shares:?}");
        }
    }

    #[test]
    fn a_narrowed_run_is_one_lane_and_the_three_carry_the_workspace() {
        let list = vec!["sf-testkit".to_string(), "sf-net".to_string()];
        let lane = package_lane(&list, 12);
        assert_eq!(
            lane.args.join(" "),
            "test -p sf-testkit -p sf-net --no-fail-fast"
        );
        assert_eq!(lane.slug, "changed");
        assert_eq!(lane.threads, 12, "a single lane keeps the whole machine");
        let lane = workspace_lane(4);
        assert_eq!(lane.args.join(" "), "test --workspace --no-fail-fast");
        assert_eq!(lane.slug, "workspace");

        let root = rust_root();
        let lanes = plan(&root, thread_shares(12)).expect("the workspace package list resolves");
        assert_eq!(lanes.len(), 3);
        assert_eq!(
            lanes.first().map(|l| l.slug),
            Some("openforce"),
            "the first lane is the game's own package"
        );
        assert!(lanes.iter().all(|l| l.threads >= 1));
        assert!(lanes
            .iter()
            .all(|l| l.args.starts_with(&["test".to_string()])));
        // Every workspace package is in exactly one lane: a package no lane names would lose its
        // tests silently.
        let all = workspace_package_names(&root).expect("the workspace package list resolves");
        let mut named: Vec<String> = Vec::new();
        for lane in &lanes {
            let mut it = lane.args.iter().skip(1);
            while let Some(arg) = it.next() {
                if arg == "-p" {
                    if let Some(name) = it.next() {
                        named.push(name.clone());
                    }
                }
            }
        }
        named.sort();
        let mut expected = all.clone();
        expected.sort();
        assert_eq!(
            named, expected,
            "the three lanes' packages are the workspace"
        );
    }
}
