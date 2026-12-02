// SPDX-License-Identifier: GPL-3.0-or-later
//! After a ready-made texture set (HRT) was installed: `textures_hd.ofpak` is made the one
//! combined pack (`sfkit::hdcombine`, the `pack.hrt` rules), and the old overlay packs in
//! `patches/` that would win over it are offered for removal.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use sf_core::error::R;
use sfkit::hdcombine;
use sfkit::jobs::Watcher;

/// What became of the install's HD pack.
#[derive(Clone, Debug, Default)]
pub struct Finished {
    /// The lines to say, in order.
    pub lines: Vec<String>,
}

/// Trim `<gamedata>/textures_hd.ofpak` by the combined pack's rules (the HD pack's own pictures
/// stay only where the set has none and the game would draw them), then deal with the old
/// overlays: removed only with `remove` and only when the new pack holds every picture of theirs.
pub fn finish(
    gamedata: &Path,
    original: &Path,
    work: PathBuf,
    remove: bool,
    watcher: &Watcher,
) -> R<Finished> {
    let pack = gamedata.join("textures_hd.ofpak");
    let mut done = Finished::default();
    if !pack.is_file() {
        return Ok(done);
    }
    let spec = hdcombine::Spec {
        base: Some(pack.clone()),
        out: pack.clone(),
        work: work.clone(),
        install: original.to_path_buf(),
        ..hdcombine::Spec::default()
    };
    let ctx = sfkit::commands::Context::new(gamedata);
    let report = hdcombine::combine(&ctx, &spec, watcher)?;
    let _ = std::fs::remove_dir_all(&work);
    let number = |key: &str| {
        report
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let size = std::fs::metadata(&pack).map_or(0, |m| m.len());
    done.lines.push(format!(
        "textures_hd.ofpak: {} picture(s) of the set, {} of the HD pack where the set has none, \
         {} left to the shipped textures, {:.2} GB",
        number("set_pictures"),
        number("own_pictures"),
        number("left_out"),
        size as f64 / 1.0e9
    ));
    let left_out: BTreeSet<String> = report
        .get("left_out_stems")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    for patch in hdcombine::leftover_overlays(gamedata) {
        let name = format!(
            "patches/{}",
            patch.file_name().unwrap_or_default().to_string_lossy()
        );
        let missing = hdcombine::uncovered(&patch, &pack, &left_out)?;
        done.lines.push(if missing > 0 {
            format!(
                "{name} is kept: it holds {missing} picture(s) the new textures_hd.ofpak lacks \
                 (it still wins over the new pack)"
            )
        } else if !remove {
            format!(
                "{name} is not needed any more: textures_hd.ofpak holds its pictures. It still \
                 wins over the new pack; delete it, or run again with \"Remove the old HRT \
                 packs\" (--remove-hrt-patches)"
            )
        } else {
            match std::fs::remove_file(&patch) {
                Ok(()) => format!("{name} removed: textures_hd.ofpak holds its pictures"),
                Err(e) => format!("{name} could not be removed: {e}"),
            }
        });
    }
    Ok(done)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn an_old_overlay_with_a_picture_the_pack_lacks_is_not_covered() {
        let root = std::env::temp_dir().join(format!("of-hrtfinish-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("patches")).unwrap();
        let write = |path: PathBuf, stems: &[&str]| {
            let mut writer = sf_pack::PackWriter::new();
            for stem in stems {
                writer.add(sf_pack::EntryInput::new(
                    format!("textures_hd/{stem}.ktx2"),
                    b"x".to_vec(),
                ));
            }
            std::fs::write(path, writer.finish().unwrap()).unwrap();
        };
        write(root.join("textures_hd.ofpak"), &["a"]);
        write(root.join("patches/hrt-x2.ofpak"), &["a", "ui_refused"]);
        write(root.join("patches/other.ofpak"), &["b"]);
        let overlays = hdcombine::leftover_overlays(&root);
        assert_eq!(overlays, vec![root.join("patches/hrt-x2.ofpak")]);
        let pack = root.join("textures_hd.ofpak");
        let none = BTreeSet::new();
        assert_eq!(hdcombine::uncovered(&overlays[0], &pack, &none).unwrap(), 1);
        let refused: BTreeSet<String> = ["ui_refused".to_string()].into();
        assert_eq!(
            hdcombine::uncovered(&overlays[0], &pack, &refused).unwrap(),
            0
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
