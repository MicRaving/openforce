// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask native`: native-resolution digests of 2-D screens (UI-GOLDEN, UI-01-147).
//!
//! The 320-px goldens (`golden.rs`) cannot show clipped text, icon defects or one-pixel seams, and
//! a native capture holds the game's art, which the repo never stores. So a native capture is kept
//! as a **digest**: a 128-bit hash of its pixels (two FNV-1a runs), written to a committed sidecar
//! `apps/openforce/scenarios/native/digests/<scenario>.json`. A mismatch is exact (one pixel), the
//! run's PNG is kept under `target/native-diff/<scenario>/`, and when the previous passing PNG is in
//! the local baseline (`target/native-baseline/`) a diff crop is written beside it.
//!
//! The scenarios are `apps/openforce/scenarios/native/*.scn` (1920 x 1080); that folder is not read
//! by `xtask scenarios`, and this command is not part of `ci` or `gate`. Digests are exact on one
//! machine's GPU and driver; a different adapter may need `--approve` once.
//!
//! ```text
//! cargo xtask native                  # play every native scenario, compare with the digests
//! cargo xtask native --only native_shell
//! cargo xtask native --no-run         # compare the last run again
//! cargo xtask native --approve        # write the digests (and the local baseline) of the last run
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::golden::{self, Rgb};

/// The folder of the native scenarios.
pub fn scenario_dir(rust_root: &Path) -> PathBuf {
    rust_root
        .join("apps")
        .join("openforce")
        .join("scenarios")
        .join("native")
}

fn digest_path(rust_root: &Path, scenario: &str) -> PathBuf {
    scenario_dir(rust_root)
        .join("digests")
        .join(format!("{scenario}.json"))
}

fn run_root(rust_root: &Path) -> PathBuf {
    rust_root.join("target").join("native-runs")
}

fn baseline_path(rust_root: &Path, scenario: &str, key: &str) -> PathBuf {
    rust_root
        .join("target")
        .join("native-baseline")
        .join(scenario)
        .join(format!("{}.png", safe(key)))
}

fn diff_dir(rust_root: &Path, scenario: &str) -> PathBuf {
    rust_root.join("target").join("native-diff").join(scenario)
}

/// A capture key as a file name.
fn safe(key: &str) -> String {
    key.replace('#', "_")
}

/// The 128-bit digest of an image: its size and pixels through two FNV-1a runs, as 32 hex digits.
pub fn digest(img: &Rgb) -> String {
    let run = |basis: u64| {
        let mut h = basis;
        let mut eat = |b: u8| {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        };
        for b in (img.w as u64).to_le_bytes() {
            eat(b);
        }
        for b in (img.h as u64).to_le_bytes() {
            eat(b);
        }
        for &b in &img.px {
            eat(b);
        }
        h
    };
    format!(
        "{:016x}{:016x}",
        run(0xcbf2_9ce4_8422_2325),
        run(0x8422_2325_cbf2_9ce4)
    )
}

/// The bounding box `(x0, y0, x1, y1)` (exclusive end) of the pixels two same-size images differ in.
pub fn diff_box(a: &Rgb, b: &Rgb) -> Option<(usize, usize, usize, usize)> {
    if a.w != b.w || a.h != b.h {
        return None;
    }
    let mut bb: Option<(usize, usize, usize, usize)> = None;
    for y in 0..a.h {
        for x in 0..a.w {
            let i = (y * a.w + x) * 3;
            if a.px.get(i..i + 3) != b.px.get(i..i + 3) {
                bb = Some(match bb {
                    None => (x, y, x + 1, y + 1),
                    Some((x0, y0, x1, y1)) => (x0.min(x), y0.min(y), x1.max(x + 1), y1.max(y + 1)),
                });
            }
        }
    }
    bb
}

/// The pixel at byte offset `i` (black when out of range).
fn pixel(img: &Rgb, i: usize) -> [u8; 3] {
    match img.px.get(i..i + 3) {
        Some([r, g, b]) => [*r, *g, *b],
        _ => [0; 3],
    }
}

/// The diff crop: the differing area (padded) of the baseline and of the new capture side by side,
/// each enlarged twice, with the differing pixels of the new one painted magenta in a third panel.
pub fn diff_crop(old: &Rgb, new: &Rgb, bb: (usize, usize, usize, usize)) -> Rgb {
    const PAD: usize = 12;
    const ZOOM: usize = 2;
    let x0 = bb.0.saturating_sub(PAD);
    let y0 = bb.1.saturating_sub(PAD);
    let x1 = (bb.2 + PAD).min(new.w);
    let y1 = (bb.3 + PAD).min(new.h);
    let (cw, ch) = (x1 - x0, y1 - y0);
    let panel = cw * ZOOM;
    let mut out = Rgb {
        w: panel * 3 + 8,
        h: ch * ZOOM,
        px: vec![40; (panel * 3 + 8) * ch * ZOOM * 3],
    };
    for y in 0..ch * ZOOM {
        for x in 0..panel {
            let (sx, sy) = (x0 + x / ZOOM, y0 + y / ZOOM);
            let i = (sy * new.w + sx) * 3;
            let o = pixel(old, i);
            let n = pixel(new, i);
            let mark = if o == n { n } else { [255, 0, 255] };
            for (k, c) in [o, n, mark].into_iter().enumerate() {
                let at = (y * out.w + k * (panel + 4) + x) * 3;
                if let Some(dst) = out.px.get_mut(at..at + 3) {
                    dst.copy_from_slice(&c);
                }
            }
        }
    }
    out
}

/// Digests by capture key, as the sidecar holds them.
type Digests = BTreeMap<String, String>;

fn read_digests(path: &Path) -> Result<Digests, String> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    parse_digests(&text)
}

fn parse_digests(text: &str) -> Result<Digests, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let map = v
        .get("captures")
        .and_then(|c| c.as_object())
        .ok_or("no `captures` object")?;
    let mut out = Digests::new();
    for (k, d) in map {
        let hex = d
            .as_str()
            .ok_or_else(|| format!("capture {k}: the digest is not a string"))?;
        out.insert(k.clone(), hex.to_string());
    }
    Ok(out)
}

fn write_digests(path: &Path, size: (usize, usize), digests: &Digests) -> Result<(), String> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    let caps: serde_json::Map<String, serde_json::Value> = digests
        .iter()
        .map(|(k, d)| (k.clone(), serde_json::Value::String(d.clone())))
        .collect();
    let doc = serde_json::json!({
        "note": "native-resolution digests (cargo xtask native); no pixels, no game art",
        "size": [size.0, size.1],
        "captures": caps,
    });
    let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
    std::fs::write(path, text + "\n").map_err(|e| format!("{}: {e}", path.display()))
}

/// What one capture came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Match,
    Mismatch,
    New,
}

/// The verdicts by key, the run's digests and the capture size.
type Compared = (Vec<(String, Verdict)>, Digests, (usize, usize));

/// Compare a run's captures of one scenario with its stored digests; returns the verdicts by key.
fn compare_scenario(rust_root: &Path, scenario: &str, run_dir: &Path) -> Result<Compared, String> {
    let stored = read_digests(&digest_path(rust_root, scenario)).unwrap_or_default();
    let mut now = Digests::new();
    let mut out = Vec::new();
    let mut size = (0, 0);
    for (key, path) in golden::run_captures(run_dir) {
        let img = golden::load_png(&path)?;
        size = (img.w, img.h);
        let d = digest(&img);
        let verdict = match stored.get(&key) {
            Some(s) if *s == d => Verdict::Match,
            Some(_) => Verdict::Mismatch,
            None => Verdict::New,
        };
        if verdict != Verdict::Match {
            let dir = diff_dir(rust_root, scenario);
            golden::save_png(&dir.join(format!("{}.png", safe(&key))), &img)?;
            let base = baseline_path(rust_root, scenario, &key);
            if let Ok(old) = golden::load_png(&base) {
                if let Some(bb) = diff_box(&old, &img) {
                    let crop = diff_crop(&old, &img, bb);
                    golden::save_png(&dir.join(format!("{}.diff.png", safe(&key))), &crop)?;
                }
            }
        }
        now.insert(key.clone(), d);
        out.push((key, verdict));
    }
    // A stored key the run no longer produced is a mismatch too (a removed or renamed capture).
    for key in stored.keys() {
        if !now.contains_key(key) {
            out.push((key.clone(), Verdict::Mismatch));
        }
    }
    Ok((out, now, size))
}

/// The scenarios of the native folder, sorted.
fn scenarios(rust_root: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(scenario_dir(rust_root))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("scn"))
                .then(|| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
                .flatten()
        })
        .collect();
    names.sort();
    names
}

fn corpus_roots(rust_root: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let have = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let tree = rust_root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    (
        have("SPELLFORCE_INSTALL").or_else(|| {
            Some(tree.join("game_data").join("gamefiles_shard")).filter(|p| p.is_dir())
        }),
        have("SPELLFORCE_CORPUS")
            .or_else(|| Some(tree.join("game_data").join("unpacked")).filter(|p| p.is_dir())),
    )
}

/// Options of the command.
pub struct Options<'a> {
    pub only: Option<&'a str>,
    pub no_run: bool,
    pub approve: bool,
    pub force: bool,
}

/// Run the command; the process exit code.
pub fn run(rust_root: &Path, options: Options<'_>) -> i32 {
    let all = scenarios(rust_root);
    let wanted: Vec<String> = match options.only {
        Some(list) => list.split(',').map(|s| s.trim().to_string()).collect(),
        None => all.clone(),
    };
    let unknown: Vec<&String> = wanted.iter().filter(|w| !all.contains(w)).collect();
    if !unknown.is_empty() {
        println!("[native] FAIL no such native scenario: {unknown:?} (have {all:?})");
        return 1;
    }
    let runs = run_root(rust_root);
    let mut failed = 0usize;
    if !options.no_run {
        let (Some(install), Some(corpus)) = corpus_roots(rust_root) else {
            println!("[native] SKIPPED: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not found");
            return 0;
        };
        let built = Command::new("cargo")
            .args(["build", "--release", "-p", "openforce"])
            .current_dir(rust_root)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !built {
            println!("[native] FAIL cannot build the game");
            return 1;
        }
        let target = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| rust_root.join("target"));
        let exe = target.join("release").join(if cfg!(windows) {
            "openforce.exe"
        } else {
            "openforce"
        });
        let home = sf_testkit::slots::slot_home(rust_root);
        for name in &wanted {
            // One window at a time, on the machine's GPU slots like a scenario run.
            let _slots = sf_testkit::slots::take(
                &home,
                sf_testkit::slots::slots_for_width(1920),
                options.force,
            );
            let scn = scenario_dir(rust_root).join(format!("{name}.scn"));
            let run_rel = PathBuf::from("target").join("native-runs");
            let _ = std::fs::remove_dir_all(runs.join(name));
            let status = Command::new(&exe)
                .args(["run", "--scenario"])
                .arg(&scn)
                .args(["--input", "inject", "--no-audio", "--run-dir"])
                .arg(&run_rel)
                .arg("--save-dir")
                .arg(run_rel.join(name).join("save"))
                .env("SPELLFORCE_INSTALL", &install)
                .env("SPELLFORCE_CORPUS", &corpus)
                .env("OPENFORCE_WINDOW_PHYSICAL", "1")
                .current_dir(rust_root)
                .stdin(Stdio::null())
                .status();
            match status {
                Ok(s) if s.success() => println!("[native] played {name}"),
                other => {
                    println!("[native] FAIL {name}: the scenario did not pass ({other:?})");
                    failed += 1;
                }
            }
        }
    }
    let mut mismatches = 0usize;
    let mut covered: Vec<String> = Vec::new();
    for name in &wanted {
        let dir = runs.join(name);
        if !dir.is_dir() {
            println!("[native] FAIL {name}: no run under {}", dir.display());
            failed += 1;
            continue;
        }
        let (verdicts, now, size) = match compare_scenario(rust_root, name, &dir) {
            Ok(v) => v,
            Err(e) => {
                println!("[native] FAIL {name}: {e}");
                failed += 1;
                continue;
            }
        };
        for (key, v) in &verdicts {
            match v {
                Verdict::Match => println!("[native] {name}/{key}: ok"),
                Verdict::Mismatch => {
                    println!(
                        "[native] {name}/{key}: DIFFERS (kept {})",
                        diff_dir(rust_root, name)
                            .join(format!("{}.png", safe(key)))
                            .display()
                    );
                    mismatches += 1;
                }
                Verdict::New => {
                    println!("[native] {name}/{key}: NEW (no digest yet)");
                    mismatches += 1;
                }
            }
            covered.push(format!("{name}/{key}"));
        }
        if options.approve {
            if let Err(e) = write_digests(&digest_path(rust_root, name), size, &now) {
                println!("[native] FAIL {name}: {e}");
                failed += 1;
                continue;
            }
            for (key, path) in golden::run_captures(&dir) {
                let base = baseline_path(rust_root, name, &key);
                if let Some(parent) = base.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::copy(path, base);
            }
            println!("[native] approved {name}: {} digest(s)", now.len());
        } else if verdicts.iter().all(|(_, v)| *v == Verdict::Match) {
            // A passing run becomes the local baseline for the next diff crop.
            for (key, path) in golden::run_captures(&dir) {
                let base = baseline_path(rust_root, name, &key);
                if let Some(parent) = base.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::copy(path, base);
            }
        }
    }
    println!(
        "[native] {} capture(s) covered: {}",
        covered.len(),
        covered.join(", ")
    );
    if options.approve {
        return i32::from(failed > 0);
    }
    if failed > 0 || mismatches > 0 {
        println!(
            "[native] FAIL {mismatches} capture(s) differ or are new, {failed} scenario problem(s)"
        );
        1
    } else {
        println!("[native] OK");
        0
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn grey(w: usize, h: usize, v: u8) -> Rgb {
        Rgb {
            w,
            h,
            px: vec![v; w * h * 3],
        }
    }

    #[test]
    fn one_changed_pixel_changes_the_digest_and_is_boxed() {
        let a = grey(40, 30, 7);
        let mut b = grey(40, 30, 7);
        assert_eq!(digest(&a), digest(&b));
        b.px[(12 * 40 + 9) * 3 + 1] = 8;
        assert_ne!(digest(&a), digest(&b));
        assert_eq!(diff_box(&a, &b), Some((9, 12, 10, 13)));
        assert_eq!(diff_box(&a, &a), None);
        // The size is part of the digest.
        assert_ne!(digest(&grey(30, 40, 7)), digest(&grey(40, 30, 7)));
    }

    #[test]
    fn the_diff_crop_marks_the_changed_pixel() {
        let a = grey(64, 48, 10);
        let mut b = grey(64, 48, 10);
        b.px[(20 * 64 + 30) * 3] = 99;
        let bb = diff_box(&a, &b).unwrap();
        let crop = diff_crop(&a, &b, bb);
        assert!(crop.px.chunks(3).any(|p| p == [255, 0, 255]));
        assert!(crop.w > 64 && crop.h > 0);
    }

    #[test]
    fn digests_round_trip_through_the_sidecar() {
        let dir = std::env::temp_dir().join("xtask-native-test");
        let path = dir.join("s.json");
        let mut d = Digests::new();
        d.insert("menu".into(), digest(&grey(4, 4, 1)));
        d.insert("options#2".into(), digest(&grey(4, 4, 2)));
        write_digests(&path, (1920, 1080), &d).unwrap();
        assert_eq!(read_digests(&path).unwrap(), d);
        let _ = std::fs::remove_dir_all(dir);
    }
}
