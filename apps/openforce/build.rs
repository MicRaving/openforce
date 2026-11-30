// SPDX-License-Identifier: GPL-3.0-or-later
//! The build stamp: the git commit the binary was built from. Every report and the main menu's
//! version label name it, so a running game can be matched to the tree it came from (the owner's
//! "is this build current?" question).
//!
//! It also embeds the exe icon and VERSIONINFO (`assets/icon`, Windows only; a no-op elsewhere).
use std::process::Command;

#[path = "../../assets/icon/embed_icon.rs"]
mod embed_icon;

fn main() {
    embed_icon::embed_exe(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
        &embed_icon::ExeInfo {
            product: "OpenForce",
            description: "OpenForce",
            original: "openforce.exe",
            version: env!("CARGO_PKG_VERSION"),
        },
    );
    let git = Command::new("git")
        .args(["rev-parse", "--short", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown".to_string());
    // Dirty means a tracked file differs from the commit: the untracked notes and probe files
    // that always sit in a working tree do not make a build "dirty".
    let dirty = Command::new("git")
        .args(["status", "--porcelain", "--untracked-files=no"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| !o.stdout.is_empty())
        .unwrap_or(false);
    let stamp = if dirty { format!("{git}+dirty") } else { git };
    println!("cargo:rustc-env=OPENFORCE_GIT={stamp}");
    // The main thread runs the shell, the loading and the frame on the linker's default 1 MB
    // stack. Round 64 reserved 8 MB here after the debug shell smoke overflowed during Loading
    // (0xC00000FD); the cause was the 99 KB `Shell` held by value, copied into every debug frame
    // that moved it (`smoke` 398 KB, `smoke_start` 100 KB, `options::run` 103 KB). Its game, the
    // creation and free-game screens and the hero preview are boxed now (perf-r68, PERF-01-68):
    // the debug smoke passes on a 768 KB stack, so the default reserve stands.
    // Rerun when the commit changes. `HEAD` alone names the branch ("ref: refs/heads/main") and
    // stays the same across commits, so the stamp went stale (the menu showed d7c12180 on
    // 90aa9034): watch the branch's ref file, the packed refs (where a ref lives after a gc) and
    // the index (a commit or a stage changes it; that is also when "dirty" can change). In a
    // worktree `.git` is a file, so the folders come from git itself.
    for path in git_watch_paths() {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    println!("cargo:rerun-if-changed=build.rs");
}

/// The git files whose change means another commit or another dirty state.
fn git_watch_paths() -> Vec<std::path::PathBuf> {
    let ask = |args: &[&str]| {
        Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .and_then(|o| String::from_utf8(o.stdout).ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let mut out = Vec::new();
    let (Some(git_dir), Some(common)) = (
        ask(&["rev-parse", "--absolute-git-dir"]),
        ask(&["rev-parse", "--path-format=absolute", "--git-common-dir"]),
    ) else {
        // No git (a source tarball): watch the conventional place, which may not exist.
        out.push(std::path::PathBuf::from("../../.git/HEAD"));
        return out;
    };
    let git_dir = std::path::PathBuf::from(git_dir);
    let common = std::path::PathBuf::from(common);
    out.push(git_dir.join("HEAD"));
    out.push(git_dir.join("index"));
    out.push(common.join("packed-refs"));
    if let Some(branch) = ask(&["symbolic-ref", "-q", "HEAD"]) {
        // `refs/heads/main` -> `<common>/refs/heads/main`.
        out.push(common.join(branch));
    }
    // A watched file that does not exist reruns the script on every build: a ref that lives only
    // in `packed-refs` (or no `packed-refs` yet) is covered by the other files.
    out.retain(|p| p.exists());
    out
}
