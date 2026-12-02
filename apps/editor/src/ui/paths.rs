// SPDX-License-Identifier: GPL-3.0-or-later
//! How the editor shows a folder or a file path.
//!
//! A capture must not depend on where the checkout lives. A scenario runs in a worktree under
//! `.claude\worktrees\<lane>` and its project sits in that checkout's
//! `target/editor-runs/<scenario>/work`, so a line that draws the folder as it is differs from
//! lane to lane (the Project hub's folder line, the script footer's path of the mod's copy).
//! The status line already shortens a long path in its middle (`crate::app::shorten_path`), but
//! that still keeps the first component; this shows a path that lies under the editor's working
//! folder relative to it - `target/editor-runs/hub25_hub/work/project` - which is the same
//! picture in every checkout and still names the folder the modder works in. A path outside it
//! (the installed game scripts, a folder the modder picked elsewhere) is shown as it is, which
//! does not depend on the checkout either.

use std::path::Path;

/// `path` as the editor draws it: relative to the working folder when it lies under it, else
/// unchanged. The relative form uses `/` on every platform, like the project's own folder
/// strings (`target/editor-runs/<scenario>/work`).
pub fn display(path: &Path) -> String {
    let Ok(cwd) = std::env::current_dir() else {
        return path.display().to_string();
    };
    let Ok(rest) = path.strip_prefix(&cwd) else {
        return path.display().to_string();
    };
    if rest.as_os_str().is_empty() {
        return ".".to_string();
    }
    rest.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::panic)]

    use super::*;

    /// A project under the checkout is drawn without the checkout, so two worktrees of the same
    /// scenario produce the same words; a folder elsewhere keeps its own path.
    #[test]
    fn a_path_under_the_working_folder_is_shown_relative() {
        let cwd = std::env::current_dir().unwrap();
        let inside = cwd
            .join("target")
            .join("editor-runs")
            .join("hub25_hub")
            .join("work")
            .join("project");
        assert_eq!(
            display(&inside),
            "target/editor-runs/hub25_hub/work/project"
        );
        assert_eq!(display(&cwd), ".");
        let outside = if cfg!(windows) {
            Path::new(r"C:\somewhere\else\mod")
        } else {
            Path::new("/somewhere/else/mod")
        };
        assert_eq!(display(outside), outside.display().to_string());
    }
}
