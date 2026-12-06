// SPDX-License-Identifier: GPL-3.0-or-later
//! Export one retail figure as Wavefront `.obj`: its bind pose and one animation frame.
//!
//! ```text
//! set SPELLFORCE2_INSTALL=D:\Program Files\Steam\steamapps\common\Spellforce 2 Gold Edition
//! set SF2_ASSETS_OUT=D:\spellforce_reconstruction\Rust\target\sf2_lanes\assets
//! cargo run -p sf2-assets --example export_figure
//! ```
//!
//! The default figure is the Realm Guard (`figure_human_guard.drs`), the most common human unit:
//! three meshes, a 45-bone skeleton, a 988-entry skin and its `idle` clip out of the animation set.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use sf2_assets::ams::AnimSet;
use sf2_assets::drs::Drs;
use sf2_assets::figure::Figure;
use sf2_assets::obj::{write_figure, Mode};
use sf2_assets::ska::Clip;

const FIGURE: &str = r"base\gfx\figures\fraction_1\figure_human_guard.drs";

fn main() {
    let install = std::env::var("SPELLFORCE2_INSTALL").expect("SPELLFORCE2_INSTALL is not set");
    let out = std::env::var("SF2_ASSETS_OUT").map_or_else(
        |_| PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\sf2_lanes\assets"),
        PathBuf::from,
    );
    std::fs::create_dir_all(&out).expect("out directory");

    let mount = mount(Path::new(&install));
    let bytes = mount.read(FIGURE).expect("the figure");
    let drs = Drs::parse(&bytes).expect("a drs");
    let figure = Figure::from_drs(&drs).expect("a skinned figure");
    println!(
        "{}: {} meshes, {} bones, {} skin entries, {} geometry vertices, {} skin misses",
        FIGURE,
        figure.mesh_file.meshes.len(),
        figure.skeleton.len(),
        figure.skin.vertices.len(),
        figure.geometry.vertices.len(),
        misses(&figure),
    );

    let triangles: usize = figure
        .mesh_file
        .meshes
        .iter()
        .map(|m| m.triangle_count())
        .sum();
    let vertices: usize = figure
        .mesh_file
        .meshes
        .iter()
        .map(|m| m.vertex_count as usize)
        .sum();
    println!("{vertices} vertices, {triangles} triangles");

    // Bind pose: the skinning matrices are the identity, so the stored vertices are used as is.
    let bind = figure.pose(None, 0.0, false);
    let matrices = figure.skin_matrices(&bind);
    let bind_obj = write_figure(&figure, &matrices, Mode::Bind, "bind pose");
    write(&out, "figure_human_guard_bind.obj", &bind_obj);

    // One animation frame out of the figure's own animation set.
    let ams_name = format!("{}.ams", FIGURE.trim_end_matches(".drs"));
    let mut clip_name = None;
    if let Ok(ams_bytes) = mount.read(&ams_name) {
        let set = AnimSet::parse(&ams_bytes);
        if let Some(variant) = set.default_variant(0) {
            println!(
                "idle variant: {} (weight {:?}), slots {}",
                variant.path,
                variant.weight,
                set.slots.len()
            );
            clip_name = Some(variant.path.clone());
        }
        for slot in &set.slots {
            if let Some(bone) = &slot.bone {
                println!("   slot {:12} -> {bone}", slot.name);
            }
        }
    }
    let clip_name = clip_name.expect("an idle variant");
    let clip_path = clip_name.trim_start_matches("./").replace('/', "\\");
    let clip_bytes = mount.read(&clip_path).expect("the idle clip");
    let clip = Clip::read(&clip_bytes).expect("a clip");
    println!(
        "clip {clip_path}: type {}, {} tracks, {} keys, {} s",
        clip.clip_type,
        clip.tracks.len(),
        clip.keys.len(),
        clip.duration
    );

    // A third of the way into the clip, where a walk/idle has moved off the bind pose.
    let seconds = clip.duration * 0.4;
    let tracked = (0..figure.skeleton.len())
        .filter(|index| {
            let hash = figure.pose_hash(*index);
            clip.tracks.iter().any(|track| track.bone_id == hash)
        })
        .count();
    println!(
        "{tracked}/{} bones are animated by the clip",
        figure.skeleton.len()
    );

    let pose = figure.pose(Some(&clip), seconds, true);
    let matrices = figure.skin_matrices(&pose);
    let identity = sf2_assets::math::identity();
    let moved = matrices
        .iter()
        .filter(|m| {
            m.iter()
                .zip(identity.iter())
                .any(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| (x - y).abs() > 1e-4))
        })
        .count();
    println!(
        "{moved}/{} skin matrices differ from the identity",
        matrices.len()
    );
    let posed = write_figure(
        &figure,
        &matrices,
        Mode::Posed,
        &format!("idle at {seconds:.3} s of {:.3} s", clip.duration),
    );
    write(&out, "figure_human_guard_idle.obj", &posed);
    println!("wrote two .obj files to {}", out.display());
}

fn misses(figure: &Figure) -> usize {
    let mut missed = 0;
    for (mesh_index, mesh) in figure.mesh_file.meshes.iter().enumerate() {
        for vertex in 0..mesh.vertex_count as usize {
            if figure.skin_for_vertex(mesh_index, vertex).is_none() {
                missed += 1;
            }
        }
    }
    missed
}

fn write(dir: &Path, name: &str, text: &str) {
    let path = dir.join(name);
    std::fs::write(&path, text).expect("write");
    println!("{} ({})", path.display(), text.len());
}

fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(install);
    mount
}
