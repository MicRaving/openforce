// SPDX-License-Identifier: GPL-3.0-or-later
//! Which platform's scripts solve which quest (ours, HINTS-01-04): the quest book's "next step
//! on map ..." line and the travel window's mark.
//!
//! Nothing runs: the platform folders `script/p<id>/` are read once and each chunk that names
//! `QuestSolve` is walked for the call the shipped scripts write, `QuestSolve{QuestId = n, ...}`
//! (a `GETGLOBAL QuestSolve`, a table constructor with the key `QuestId` and a literal number, a
//! call). The retail paks carry Lua 4.0 bytecode; a mod's source file is compiled first. A file
//! that does not load and a call with a computed id contribute nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, OnceLock};

use sf_lua::bcexec::{
    OP_CALL, OP_CREATETABLE, OP_GETGLOBAL, OP_PUSHINT, OP_PUSHNUM, OP_PUSHSTRING, OP_SETMAP,
    OP_TAILCALL,
};
use sf_lua::BcProto;

use crate::files::ScriptFiles;

/// Quest id to the platforms (table 2052) whose scripts call `QuestSolve` on it.
pub type SolveMaps = BTreeMap<u32, BTreeSet<u32>>;

const CALL: &[u8] = b"QuestSolve";
/// Excess of a signed instruction argument (the 26-bit `S` field).
const S_EXCESS: i64 = (1 << 25) - 1;
/// How far a constructor may reach behind `CREATETABLE` (the shipped ones have at most 3 keys).
const REACH: usize = 16;
/// The platform number of a script key `script/p<id>/...`.
fn platform_of(key: &str) -> Option<u32> {
    let rest = key.strip_prefix("script/p")?;
    let (id, tail) = rest.split_once('/')?;
    (tail.ends_with(".lua") && !tail.contains('/'))
        .then(|| id.parse().ok())
        .flatten()
}

/// A read that may still be running: empty until the reader thread has finished.
pub type Solved = Arc<OnceLock<Arc<SolveMaps>>>;

/// The one read of a mounted file set, on a thread of its own, kept for as long as the key (what
/// is mounted) stays the same. The reader mounts its own file set, so it shares nothing with the
/// running game.
#[derive(Debug)]
pub struct SolveCache<K> {
    slot: Option<(K, Solved)>,
}

impl<K> Default for SolveCache<K> {
    fn default() -> Self {
        Self { slot: None }
    }
}

impl<K: PartialEq> SolveCache<K> {
    /// The read for `key`: the one kept, else `read` started now. A read that fails is said in the
    /// log and tried once more; failed twice, no map is known for these mounts. A thread that
    /// cannot be started leaves nothing kept, so the next ask tries again.
    pub fn get(
        &mut self,
        key: K,
        read: impl Fn() -> Result<SolveMaps, String> + Send + 'static,
    ) -> Solved {
        if let Some((_, solved)) = self.slot.as_ref().filter(|(kept, _)| *kept == key) {
            return Arc::clone(solved);
        }
        let solved = Solved::default();
        let out = Arc::clone(&solved);
        let started = std::thread::Builder::new()
            .name("quest-maps".into())
            .spawn(move || {
                let started = std::time::Instant::now(); // determinism: allow the background read's duration feeds its diagnostic log line and nothing else
                let maps = twice(&read);
                eprintln!(
                    "spellforce: quest maps: {} quests read in {} ms (background)",
                    maps.len(),
                    started.elapsed().as_millis()
                );
                // The only writer of this cell.
                let _ = out.set(Arc::new(maps));
            });
        self.slot = started.is_ok().then(|| (key, Arc::clone(&solved)));
        solved
    }
}

/// What `read` gives, on its second try if the first fails (a file another program holds for a
/// moment), a panic counted as a failure.
fn twice(read: &dyn Fn() -> Result<SolveMaps, String>) -> SolveMaps {
    for (left, then) in [(true, "tried once more"), (false, "given up")] {
        let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(read));
        match done.unwrap_or_else(|_| Err("the reader panicked".into())) {
            Ok(maps) => return maps,
            Err(e) => eprintln!("spellforce: warning: the quest maps are not read: {e}; {then}"),
        }
        if left {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
    }
    SolveMaps::new()
}

/// Read every platform folder's scripts. A script that cannot be read is tried once more and then
/// left out, with a line in the log.
pub fn solve_maps(files: &ScriptFiles) -> SolveMaps {
    let mut out = SolveMaps::new();
    for key in files.list("script/p") {
        let Some(platform) = platform_of(&key) else {
            continue;
        };
        let Some(bytes) = files.read(&key).or_else(|| files.read(&key)) else {
            eprintln!("spellforce: warning: the quest maps leave out {key}: it cannot be read");
            continue;
        };
        for quest in solved_quests(&key, &bytes) {
            out.entry(quest).or_default().insert(platform);
        }
    }
    out
}

/// The quests one chunk solves; empty for a chunk that does not name the call or does not load.
pub fn solved_quests(name: &str, bytes: &[u8]) -> BTreeSet<u32> {
    let mut out = BTreeSet::new();
    if !bytes.windows(CALL.len()).any(|w| w == CALL) {
        return out;
    }
    let proto = if bytes.first() == Some(&0x1B) {
        sf_lua::undump(name, bytes)
    } else {
        sf_lua::compile(name, bytes)
    };
    if let Ok(proto) = proto {
        walk(&proto, &mut out, 0);
    }
    out
}

fn walk(proto: &BcProto, out: &mut BTreeSet<u32>, depth: u32) {
    let code = &proto.code;
    let text = |w: u32| proto.kstr.get((w >> 6) as usize).and_then(Option::as_deref);
    for (at, &w) in code.iter().enumerate() {
        if w & 0x3f != OP_GETGLOBAL || text(w) != Some(CALL) {
            continue;
        }
        let Some(&next) = code.get(at + 1) else {
            continue;
        };
        if next & 0x3f != OP_CREATETABLE {
            continue;
        }
        let body = code.get(at + 2..).unwrap_or_default();
        let body = body.get(..REACH).unwrap_or(body);
        let end = body
            .iter()
            .position(|&w| matches!(w & 0x3f, OP_CALL | OP_TAILCALL | OP_SETMAP))
            .unwrap_or(body.len());
        let body = body.get(..end).unwrap_or_default();
        for pair in body.windows(2) {
            let &[key, value] = pair else {
                continue;
            };
            if key & 0x3f != OP_PUSHSTRING || text(key) != Some(b"QuestId".as_slice()) {
                continue;
            }
            let id = match value & 0x3f {
                OP_PUSHINT => Some((i64::from(value >> 6) - S_EXCESS) as f64),
                OP_PUSHNUM => proto.knum.get((value >> 6) as usize).copied(),
                _ => None,
            };
            if let Some(id) = id.filter(|n| *n >= 1.0 && *n <= f64::from(u32::MAX)) {
                out.insert(id as u32);
            }
        }
    }
    // The loader bounds the nesting; a second bound keeps this walk safe on its own.
    if depth < 32 {
        for child in &proto.kproto {
            walk(child, out, depth + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    /// What the read gives, `None` when the reader does not finish.
    fn wait(solved: &Solved) -> Option<SolveMaps> {
        for _ in 0..2000 {
            if let Some(maps) = solved.get() {
                return Some((**maps).clone());
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        None
    }

    fn one(quest: u32) -> SolveMaps {
        SolveMaps::from([(quest, BTreeSet::from([1]))])
    }

    #[test]
    fn a_read_is_empty_until_done_kept_for_its_mounts_and_redone_for_others() {
        let mut cache = SolveCache::<&str>::default();
        let (go, gate) = mpsc::channel::<()>();
        let first = cache.get("plain", move || {
            let _ = gate.recv();
            Ok(one(1))
        });
        assert!(first.get().is_none(), "not ready while the reader runs");
        // A map change asks again with the same mounts: the same read, no second reader.
        let again = cache.get("plain", || Err("read twice".into()));
        assert!(Arc::ptr_eq(&first, &again));
        let _ = go.send(());
        assert_eq!(wait(&first), Some(one(1)));
        assert!(again.get().is_some(), "ready");
        let kept = cache.get("plain", || Err("read twice".into()));
        assert_eq!(kept.get().map(|m| (**m).clone()), Some(one(1)));
        // Other mounts: a new read.
        let other = cache.get("with a mod", || Ok(one(2)));
        assert!(!Arc::ptr_eq(&first, &other));
        assert_eq!(wait(&other), Some(one(2)));
    }

    #[test]
    fn a_failed_read_is_tried_once_more_and_no_more() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let mut cache = SolveCache::<&str>::default();
        let tries = Arc::new(AtomicU32::new(0));
        let count = Arc::clone(&tries);
        let second = cache.get("held for a moment", move || {
            match count.fetch_add(1, Ordering::Relaxed) {
                0 => Err("in use".into()),
                _ => Ok(one(3)),
            }
        });
        assert_eq!(wait(&second), Some(one(3)));
        assert_eq!(tries.load(Ordering::Relaxed), 2);
        let count = Arc::clone(&tries);
        let never = cache.get("gone", move || {
            count.fetch_add(1, Ordering::Relaxed);
            Err("no such folder".into())
        });
        assert_eq!(
            wait(&never),
            Some(SolveMaps::new()),
            "done, and nothing known"
        );
        assert_eq!(tries.load(Ordering::Relaxed), 4);
    }

    #[test]
    fn a_literal_solve_call_is_found_at_any_depth_and_nothing_else() {
        let src = br#"
            QuestBegin{QuestId = 5}
            function f()
                Act{ QuestSolve{QuestId = 7}, QuestSolve{QuestId = 9, ActivateNextQuest = TRUE} }
            end
            QuestSolve{QuestId = q}
            QuestState{QuestId = 11}
        "#;
        assert_eq!(solved_quests("t", src), BTreeSet::from([7, 9]));
        assert!(solved_quests("t", b"QuestBegin{QuestId = 5}").is_empty());
        assert!(solved_quests("t", b"\x1bLua QuestSolve").is_empty());
        assert!(solved_quests("t", b"QuestSolve{ (").is_empty());
    }

    #[test]
    fn only_platform_folders_count() {
        assert_eq!(platform_of("script/p63/n0.lua"), Some(63));
        assert_eq!(platform_of("script/p200/n12.lua"), Some(200));
        assert_eq!(platform_of("script/gdsquestrewards.lua"), None);
        assert_eq!(platform_of("script/p1/sub/n0.lua"), None);
        assert_eq!(platform_of("script/pfoo/n0.lua"), None);
    }
}
