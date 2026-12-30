// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod's script scan (EDAUD-32): every script of the mod checked on a worker thread, so the
//! Problems list holds the mod's other scripts and does not change with whichever file is open.
//!
//! The open buffer's rows stay live (its idle check, UX-04); the scan covers the files the open
//! buffer does not hold. A file is read through the staged store ([`Buffer::open`]), so an edit
//! that waits for the one Save is checked as it now stands.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use super::buffer::Buffer;
use super::check::{self, Problem};

/// One scanned file's findings.
#[derive(Debug, Clone)]
pub struct FileCheck {
    pub path: PathBuf,
    /// The label the list shows the file by.
    pub label: String,
    pub problems: Vec<Problem>,
}

/// Check the given files (the mod's own scripts, label and path) with the one parser.
fn check_all(files: Vec<(String, PathBuf)>) -> Vec<FileCheck> {
    files
        .into_iter()
        .map(|(label, path)| FileCheck {
            problems: match Buffer::open(&path) {
                Ok(buffer) => check::check(&label, buffer.text()),
                Err(e) => vec![Problem {
                    line: 1,
                    message: format!("the script cannot be read: {e}"),
                }],
            },
            label,
            path,
        })
        .collect()
}

/// Start the scan of `files` on a worker thread and hand the whole set over the receiver once.
/// When a thread cannot start, the set is checked on the calling thread once and sent from
/// there - the caller polls the same receiver either way.
pub fn spawn(files: Vec<(String, PathBuf)>) -> Receiver<Vec<FileCheck>> {
    let (send, recv) = std::sync::mpsc::channel();
    let started = std::thread::Builder::new()
        .name("editor-script-scan".to_string())
        .spawn({
            let files = files.clone();
            let send = send.clone();
            move || {
                let _ = send.send(check_all(files));
            }
        });
    if started.is_err() {
        let _ = send.send(check_all(files));
    }
    recv
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_scan_checks_each_file_and_reports_its_line() {
        let dir = std::env::temp_dir().join(format!("editor-script-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("good.lua");
        let bad = dir.join("bad.lua");
        std::fs::write(&good, b"x = 1\n").unwrap();
        std::fs::write(&bad, b"if x then\n  y = 1\n").unwrap();
        let recv = spawn(vec![
            ("good.lua".to_string(), good.clone()),
            ("bad.lua".to_string(), bad.clone()),
        ]);
        let results = recv.recv().expect("the scan sends once");
        assert_eq!(results.len(), 2);
        let bad_row = results.iter().find(|r| r.path == bad).expect("bad.lua");
        assert_eq!(bad_row.problems.len(), 1);
        let good_row = results.iter().find(|r| r.path == good).expect("good.lua");
        assert!(good_row.problems.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
