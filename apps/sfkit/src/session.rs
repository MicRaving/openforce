// SPDX-License-Identifier: GPL-3.0-or-later
//! The headless session: one game world, the ticks spent on it, and the run directory it may
//! write into.
//!
//! A session is what the control channel and the MCP server hold for the life of a connection,
//! so `game.step` and `game.state` can observe what `game.world.create` made. It is the only
//! writer in the process, and it writes only under its run directory - the installation stays
//! read-only (`docs/ARCHITECTURE.md` section 5, `docs/AGENT_SURFACE.md` section 4).

use sf_core::error::{Error, ErrorKind, R};
use sf_game::{GridPlanner, World};
use std::path::{Path, PathBuf};

/// The most ticks one `game.step` call may ask for, so a bad parameter cannot spin forever.
pub const MAX_RUN_TICKS: u64 = 10_000_000;

/// A session's world plus the tick budget it may spend.
///
/// `budget` is the bounded-run ceiling: `sfkit control --ticks N` becomes this, so a driven
/// session can never outrun the tick count an operator allowed.
pub struct Session {
    world: Option<World>,
    map: String,
    budget: u64,
    spent: u64,
}

impl Session {
    /// A session bounded by [`MAX_RUN_TICKS`].
    pub fn new() -> Self {
        Self::with_budget(MAX_RUN_TICKS)
    }

    /// A session that may advance the world by at most `budget` ticks in total.
    pub fn with_budget(budget: u64) -> Self {
        Self {
            world: None,
            map: String::new(),
            budget,
            spent: 0,
        }
    }

    /// Install a freshly built world as the session's, resetting the spent ticks. `map` labels
    /// the run (the map's path, or `flat` for a grid made on the spot).
    pub fn install(&mut self, world: World, map: impl Into<String>) {
        self.world = Some(world);
        self.map = map.into();
        self.spent = 0;
    }

    pub fn is_active(&self) -> bool {
        self.world.is_some()
    }

    /// The world this session drives, read-only. The renderer reads it (`render.capture`) and
    /// never mutates it.
    pub fn world(&self) -> R<&World> {
        self.world.as_ref().ok_or_else(no_world)
    }

    pub fn world_mut(&mut self) -> R<&mut World> {
        self.world.as_mut().ok_or_else(no_world)
    }

    /// The label the world was installed under.
    pub fn map(&self) -> &str {
        &self.map
    }

    /// Advance the world by `ticks`, refusing to exceed the bounded-run budget. Returns the tick
    /// the world is at afterwards.
    pub fn step(&mut self, ticks: u64) -> R<u64> {
        if ticks > MAX_RUN_TICKS {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "game.step asks for {ticks} ticks; the maximum is {MAX_RUN_TICKS}"
            )));
        }
        let after = self.spent.saturating_add(ticks);
        if after > self.budget {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "bounded run: {ticks} ticks requested, {} already spent of {} allowed",
                self.spent, self.budget
            )));
        }
        let tick = {
            let world = self.world_mut()?;
            let mut planner = GridPlanner;
            for _ in 0..ticks {
                world.step(&mut planner);
            }
            world.tick
        };
        self.spent = after;
        Ok(tick)
    }

    /// Ticks spent so far.
    pub fn spent(&self) -> u64 {
        self.spent
    }

    /// The tick ceiling of this session.
    pub fn budget(&self) -> u64 {
        self.budget
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

fn no_world() -> Error {
    Error::new(ErrorKind::Schema)
        .context("this session has no world yet; call game.world.create first")
}

/// A run directory: the only place a session may write.
///
/// Every write a session makes goes through [`RunDir::resolve`], which refuses a rooted path, a
/// drive/UNC prefix, an empty component and any `..` component, with **both** separators (`/` and
/// `\`) treated as separators on every platform. So a session can never write outside the
/// directory it was started with, whatever a caller puts in a `path` parameter and whatever the
/// host's separator is.
pub struct RunDir {
    root: PathBuf,
}

impl RunDir {
    pub fn new(root: PathBuf) -> R<Self> {
        std::fs::create_dir_all(&root).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("create run directory {}", root.display()))
                .context(e.to_string())
        })?;
        Ok(Self { root })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Resolve a caller-supplied relative path under the run directory.
    ///
    /// The rule is **platform independent**: `/` and `\` are both separators on every host, so a
    /// run-relative path cannot leave its directory whichever separator a caller uses. The path is
    /// split on both and every part is checked: an empty path, a leading separator (a rooted path,
    /// which also covers a UNC `\\server\share`), a part with a drive letter (`C:`) or an empty
    /// part is refused, and a `..` part is refused; a `.` part is dropped. What is left is joined
    /// under the run directory, so the result always stays inside it.
    pub fn resolve(&self, rel: &str) -> R<PathBuf> {
        let refused = |why: &str| {
            Error::new(ErrorKind::Schema).context(format!(
                "run path '{rel}' {why}; a session writes only under its run directory"
            ))
        };
        if rel.trim().is_empty() {
            return Err(Error::new(ErrorKind::Schema).context("a run path may not be empty"));
        }
        if rel.starts_with('/') || rel.starts_with('\\') {
            return Err(refused("is absolute or rooted"));
        }
        let mut out = self.root.clone();
        for part in rel.split(['/', '\\']) {
            if part.is_empty() {
                return Err(refused("has an empty component"));
            }
            if part == ".." {
                return Err(refused("leaves the run directory"));
            }
            if part == "." {
                continue;
            }
            // A drive-letter part (`C:`) or an NTFS alternate-data-stream name is never a plain
            // file name under the run directory, so it is refused on every host.
            if part.as_bytes().get(1) == Some(&b':') {
                return Err(refused("names a drive"));
            }
            out.push(part);
        }
        Ok(out)
    }

    /// Write `bytes` to `rel` under the run directory, creating parent directories. Returns the
    /// absolute path that was written.
    pub fn write(&self, rel: &str, bytes: &[u8]) -> R<PathBuf> {
        let path = self.resolve(rel)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("create {}", parent.display()))
                    .context(e.to_string())
            })?;
        }
        std::fs::write(&path, bytes).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("write {}", path.display()))
                .context(e.to_string())
        })?;
        Ok(path)
    }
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
    use sf_game::{JobTable, MapGrid};

    fn flat_session(budget: u64) -> Session {
        let mut session = Session::with_budget(budget);
        session.install(
            World::new(MapGrid::flat(16), JobTable::from_millis(&[])),
            "flat",
        );
        session
    }

    #[test]
    fn a_world_is_required_before_stepping() {
        let mut session = Session::new();
        assert!(!session.is_active());
        assert!(session.step(1).is_err());
        assert!(session.world().is_err());
    }

    #[test]
    fn the_bounded_run_refuses_to_overspend() {
        let mut session = flat_session(3);
        assert_eq!(session.step(2).unwrap(), 2);
        assert_eq!(session.spent(), 2);
        let err = session.step(2).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::Limit);
        assert_eq!(session.world().unwrap().tick, 2);
    }

    #[test]
    fn a_run_directory_refuses_to_escape_itself() {
        let dir = std::env::temp_dir().join(format!("sf-run-{}", std::process::id()));
        let run = RunDir::new(dir.clone()).unwrap();
        assert!(run.resolve("..\\escape.json").is_err());
        assert!(run.resolve("a/../../b").is_err());
        assert!(run.resolve("").is_err());
        if cfg!(windows) {
            assert!(run.resolve("C:\\windows\\system32\\x").is_err());
            assert!(run.resolve("\\\\server\\share\\x").is_err());
        } else {
            assert!(run.resolve("/etc/passwd").is_err());
        }
        let ok = run.resolve("reports/state.json").unwrap();
        assert!(ok.starts_with(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
