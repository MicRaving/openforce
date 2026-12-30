// SPDX-License-Identifier: GPL-3.0-or-later
//! O3-3 (FACE-02-38): the hair of an avatar head stays while the head asset is shown.
//!
//! Every hero head with an asset in the game folder is loaded plain and headed. The host's
//! **layer** triangles (hair hanging over the face, [`sf_render::face_head::overlay_layers`]) must
//! be drawn by the headed model exactly as by the plain one: the same corners. Before the fix the
//! assets' hide lists took the fringes and flaps with the skin under them.
//!
//! Skips without `SPELLFORCE_INSTALL` or the curated game folder
//! (`OPENFORCE_GAMEDATA`, else the shard's own conversion - `GamedataDir::resolve_shard`, never the
//! player's per-user cache; owner row 2026-11-25) and reads the head assets through that folder's
//! sources, so a packed `faces.ofpak` serves them like a loose `faces/heads/`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_face::head_asset::{read_glb, HeadAsset, Hide, PartKind};
use sf_game::figure::Weapon;
use sf_game::Figure;
use sf_render::face_head::{self, HeadHide, HeadInput, HeadLoading, HeadPartInput, HeadPartKind};
use sf_render::face_morph::MorphEntry;
use sf_render::math::Mat4;
use sf_render::scene::Vertex;
use sf_render::{Art, FigureModel, HeroLook};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

fn hero() -> Figure {
    let mut equipment = [0u16; 16];
    equipment[1] = 684;
    equipment[2] = 578;
    Figure {
        equipment,
        melee: Weapon {
            kind: 3,
            ..Weapon::default()
        },
        ..Figure::default()
    }
}
/// The renderer's form of a head asset (the app's conversion, `apps/openforce/src/play/face.rs`).
fn head_input(asset: HeadAsset) -> HeadInput {
    let kind = |p: PartKind| match p {
        PartKind::Skin => HeadPartKind::Skin,
        PartKind::Hair => HeadPartKind::Hair,
        PartKind::Eye => HeadPartKind::Eye,
        PartKind::Cornea => HeadPartKind::Cornea,
        PartKind::Teeth => HeadPartKind::Teeth,
        PartKind::Mouth => HeadPartKind::Mouth,
        PartKind::Lashes => HeadPartKind::Lashes,
        PartKind::Brows => HeadPartKind::Brows,
        PartKind::Lid => HeadPartKind::Lid,
    };
    let parts = asset
        .primitives
        .into_iter()
        .map(|p| {
            let mut morph: Vec<Vec<MorphEntry>> = vec![Vec::new(); p.positions.len()];
            for t in &p.targets {
                for d in &t.deltas {
                    if let Some(list) = morph.get_mut(d.vertex as usize) {
                        list.push(MorphEntry {
                            shape: t.shape as u32,
                            position: d.position,
                            normal: d.normal,
                        });
                    }
                }
            }
            HeadPartInput {
                kind: kind(p.part),
                vertices: p
                    .positions
                    .iter()
                    .zip(&p.normals)
                    .zip(&p.uvs)
                    .map(|((pos, n), uv)| Vertex {
                        position: *pos,
                        normal: *n,
                        uv: *uv,
                    })
                    .collect(),
                joints: p.joints,
                weights: p.weights,
                indices: p.indices,
                texture: p.base_colour,
                colour: p.colour_factor,
                morph,
            }
        })
        .collect();
    let column = |m: &[f32; 16]| {
        let mut out = [[0.0f32; 4]; 4];
        for (c, col) in out.iter_mut().enumerate() {
            for (r, v) in col.iter_mut().enumerate() {
                *v = m.get(c * 4 + r).copied().unwrap_or(0.0);
            }
        }
        Mat4(out)
    };
    HeadInput {
        host: asset.host,
        joints: asset.joints,
        inverse_bind: asset.inverse_bind.iter().map(column).collect(),
        hide: match asset.hide {
            Hide::HeadWeight(w) => HeadHide::HeadWeight(w),
            Hide::Triangles {
                ranges,
                host_triangles,
            } => HeadHide::Triangles {
                ranges,
                host_triangles,
            },
        },
        parts,
        cut: None,
        textures: asset
            .textures
            .into_iter()
            .map(|t| (t.width, t.height, t.rgba))
            .collect(),
        targets: sf_face::synth::N_SHAPES as u32,
    }
}

/// The avatar heads whose modelled face comes through a hair piece, so they get the treatment
/// (FACE-02-43). The rule finds them from the geometry; this is its measured result on the 64
/// heads, pinned so a change in the rule or the assets shows. Names are `figure_hero_*`.
// 26 since facepolish79: `female_head_blacktail`'s asset was removed from the pack in
// round 26 (INSERT_REJECTS, FACE-02-48), so the head is skipped by this measurement
// (no asset to append) and cannot be treated.
const TREATED: [&str; 26] = [
    "female_head_blacklonghair",
    "female_head_blacklonghair2",
    "female_head_blacktail2",
    "female_head_blondlonghair",
    "female_head_blondlonghair2",
    "female_head_brownlonghair",
    "female_head_darklonghair",
    "female_head_headband_short_black",
    "female_head_longhair_brown",
    "female_head_mediumhair_black",
    "female_head_mediumhair_brown",
    "female_head_ponytail_black",
    "female_head_ponytail_black2",
    "female_head_redblack",
    "female_head_redhair",
    "female_head_redlonghair",
    "female_head_whitelonghair",
    "male_head_beard_brown",
    "male_head_black_stepped",
    "male_head_brown_stepped",
    "male_head_brown_stepped_02",
    "male_head_ironheart_brown",
    "male_head_old_white",
    "male_head_red_beardstepped",
    "male_head_simple_brown",
    "male_head_stepped_black",
];

/// How many vertices of `skin` lie in front of one of `pieces`: straight over it, more than
/// [`face_head::THROUGH_MIN`] and at most [`face_head::TUCK_REACH`] off it. With their depth.
fn through(skin: &[[f32; 3]], pieces: &[[Vertex; 3]]) -> (usize, f32) {
    let hits: Vec<f32> = skin
        .iter()
        .filter_map(|p| {
            pieces
                .iter()
                .filter_map(|t| height_over(*p, t))
                .find(|h| *h > face_head::THROUGH_MIN && *h <= face_head::TUCK_REACH)
        })
        .collect();
    (hits.len(), hits.iter().copied().fold(0.0f32, f32::max))
}

/// FACE-02-42 / 43: every hair piece keeps its corners, and the head's surface does not come
/// through it. Returns `(skin vertices in front of a piece in the asset as it is, their depth,
/// the same in the headed model)`.
fn measure_pieces(
    plain: &FigureModel,
    headed: &FigureModel,
    asset: &HeadInput,
    tris: &[[u32; 3]],
) -> ((usize, f32), (usize, f32)) {
    let hair = face_head::hair_pieces(&plain.mesh.vertices, tris);
    let pieces: Vec<[Vertex; 3]> = tris
        .iter()
        .zip(&hair)
        .filter(|(_, h)| **h)
        .map(|(t, _)| t.map(|v| plain.mesh.vertices[v as usize]))
        .collect();
    let head = headed.face_head().unwrap();
    if head.hair_cover > 0 {
        assert_eq!(head.hair_cover, pieces.len());
        let drawn = headed.mesh.indices.as_chunks::<3>().0;
        for (t, _) in tris.iter().zip(&hair).filter(|(_, h)| **h) {
            assert!(drawn.contains(t), "a hair piece lost a triangle");
        }
    }
    // The asset's own vertices (the avatar assets are in the host's bind space).
    let before: Vec<[f32; 3]> = asset
        .parts
        .iter()
        .filter(|p| p.kind.takes_shipped_light())
        .flat_map(|p| p.vertices.iter().map(|v| v.position))
        .collect();
    let skin: std::collections::BTreeSet<u32> = headed
        .mesh
        .submeshes
        .iter()
        .filter(|s| {
            head.part_materials
                .iter()
                .any(|(m, k)| *m == s.material && k.takes_shipped_light())
        })
        .flat_map(|s| &headed.mesh.indices[s.first_index..s.first_index + s.index_count])
        .copied()
        .collect();
    let after: Vec<[f32; 3]> = skin
        .iter()
        .map(|v| headed.mesh.vertices[*v as usize].position)
        .collect();
    let far = |v: &[[f32; 3]]| {
        v.iter()
            .filter(|p| {
                pieces
                    .iter()
                    .filter_map(|t| height_over(**p, t))
                    .any(|h| h > face_head::TUCK_REACH && h <= face_head::TUCK_REACH_UNDER)
            })
            .count()
    };
    eprintln!(
        "HAIR-FAR {}: {} -> {} vertices {:.0}-{:.0} mm in front of a piece",
        asset.host,
        far(&before),
        far(&after),
        face_head::TUCK_REACH * 1000.0,
        face_head::TUCK_REACH_UNDER * 1000.0
    );
    (through(&before, &pieces), through(&after, &pieces))
}

/// `p`'s height over triangle `t` (positive toward the side its normals face), when `p` lies
/// straight over it.
fn height_over(p: [f32; 3], t: &[Vertex; 3]) -> Option<f32> {
    let v = |a: [f32; 3]| sf_render::math::Vec3::from_array(a);
    let [a, b, c] = t.map(|x| v(x.position));
    let cross = (b - a).cross(c - a);
    if cross.length() <= 1e-10 {
        return None;
    }
    let mut n = cross.scale(1.0 / cross.length());
    if n.dot(v(t[0].normal) + v(t[1].normal) + v(t[2].normal)) < 0.0 {
        n = n.scale(-1.0);
    }
    let h = (v(p) - a).dot(n);
    let foot = v(p) - n.scale(h);
    [(a, b), (b, c), (c, a)]
        .iter()
        .all(|(from, to)| (*to - *from).cross(foot - *from).dot((b - a).cross(c - a)) >= 0.0)
        .then_some(h)
}

/// How many of `tris` (host triangles, indices into the headed model's vertices) are jaw
/// riders (facepolish79): within the rider distance (3 mm, `RIDER_DIST`) of the modelled
/// skin in bind space - the space and bound the rider rule in `append` uses (posed
/// distances part from bind at the jaw hinge, where the skeleton pose and the morphs
/// move the same skin point differently).
fn count_jaw_riders(
    headed: &FigureModel,
    head: &sf_render::face_head::FaceHead,
    tris: &[[u32; 3]],
) -> usize {
    use sf_render::math::Vec3;
    fn closest(p: Vec3, a: Vec3, b: Vec3, c: Vec3) -> Vec3 {
        let ab = b - a;
        let ac = c - a;
        let ap = p - a;
        let d1 = ab.dot(ap);
        let d2 = ac.dot(ap);
        if d1 <= 0.0 && d2 <= 0.0 {
            return a;
        }
        let bp = p - b;
        let d3 = ab.dot(bp);
        let d4 = ac.dot(bp);
        if d3 >= 0.0 && d4 <= d3 {
            return b;
        }
        let vc = d1 * d4 - d3 * d2;
        if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
            return a + ab.scale(d1 / (d1 - d3));
        }
        let cp = p - c;
        let d5 = ab.dot(cp);
        let d6 = ac.dot(cp);
        if d6 >= 0.0 && d5 <= d6 {
            return c;
        }
        let vb = d5 * d2 - d1 * d6;
        if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
            return a + ac.scale(d2 / (d2 - d6));
        }
        let va = d3 * d6 - d5 * d4;
        if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
            return b + (c - b).scale((d4 - d3) / ((d4 - d3) + (d5 - d6)));
        }
        let denom = 1.0 / (va + vb + vc);
        a + ab.scale(vb * denom) + ac.scale(vc * denom)
    }
    let skin_bind: Vec<[Vec3; 3]> = headed
        .mesh
        .submeshes
        .iter()
        .filter(|s| {
            head.part_materials
                .iter()
                .any(|(m, k)| *m == s.material && *k == HeadPartKind::Skin)
        })
        .flat_map(|s| {
            headed.mesh.indices[s.first_index..s.first_index + s.index_count]
                .as_chunks::<3>()
                .0
                .iter()
                .copied()
        })
        .map(|t| t.map(|i| Vec3::from_array(headed.mesh.vertices[i as usize].position)))
        .collect();
    tris.iter()
        .filter(|t| {
            let c: Vec3 = t
                .iter()
                .map(|i| Vec3::from_array(headed.mesh.vertices[*i as usize].position))
                .fold(Vec3::ZERO, |a, b| a + b)
                .scale(1.0 / 3.0);
            // 5 mm, not the rider's 3: the rider measured against the second fit's skin,
            // this against the final fitted skin in the headed model, and the refit
            // after hiding the riders moves that skin by millimetres near the jaw.
            // Hair flaps hang further than 5 mm in front of the skin, so a lost flap
            // still fails here.
            skin_bind
                .iter()
                .map(|s| (c - closest(c, s[0], s[1], s[2])).length())
                .fold(f32::INFINITY, f32::min)
                <= 0.005
        })
        .count()
}

#[test]
fn the_hair_of_every_avatar_head_is_drawn_while_the_head_asset_shows() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(gamedata) = sf_assets::GamedataDir::resolve_shard() else {
        eprintln!(
            "skipped: no curated game folder ({})",
            sf_assets::SHARD_HINT
        );
        return;
    };
    let sources = gamedata.sources();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_hd_models(true);
    sf_render::hd_models::set_gamedata_dir(gamedata);
    let mut assets: BTreeMap<String, (Arc<HeadInput>, Vec<[u32; 3]>)> = BTreeMap::new();
    for name in sources.names_under("faces/heads/") {
        let stem = name
            .strip_prefix("faces/heads/")
            .and_then(|n| n.strip_suffix(".glb"))
            .map(str::to_ascii_lowercase)
            .unwrap_or_default();
        if !stem.starts_with("figure_hero_") {
            continue;
        }
        let bytes = sources.read(&name).unwrap();
        let asset = read_glb(&bytes).unwrap();
        // The host triangles the list names (one submesh: its first/count are part-local).
        let listed: Vec<[u32; 3]> = match &asset.hide {
            Hide::Triangles { ranges, .. } => ranges.clone(),
            Hide::HeadWeight(_) => Vec::new(),
        };
        assets.insert(stem, (Arc::new(head_input(asset)), listed));
    }
    if assets.is_empty() {
        eprintln!("skipped: no hero head assets");
        return;
    }
    let provider: BTreeMap<String, Arc<HeadInput>> = assets
        .iter()
        .map(|(k, (v, _))| (k.clone(), v.clone()))
        .collect();
    face_head::set_provider(move |stem: &str| provider.get(&stem.to_ascii_lowercase()).cloned());
    face_head::set_loading(HeadLoading::OnRequest);

    let mut treated_heads = std::collections::BTreeSet::new();
    let (mut heads, mut layers_total, mut listed_layers, mut lost) =
        (0usize, 0usize, 0usize, 0usize);
    let mut seen = std::collections::BTreeSet::new();
    for female in [false, true] {
        for head in 1..=64u16 {
            let look = HeroLook { head, female };
            let Some(recipe) = art.dress(&hero(), look) else {
                continue;
            };
            let Ok(plain) = FigureModel::load(&art, &recipe) else {
                continue;
            };
            let Some(stem) = plain
                .name
                .split('+')
                .map(str::to_ascii_lowercase)
                .find(|s| assets.contains_key(s))
            else {
                continue;
            };
            if !seen.insert(stem.clone()) {
                continue;
            }
            let Ok(headed) = face_head::with_heads(|| FigureModel::load(&art, &recipe)) else {
                continue;
            };
            let Some(face) = headed.face_head() else {
                eprintln!("{stem}: the asset is refused on this host");
                continue;
            };
            assert!(face.hidden_triangles > 0, "{stem}: the head hides the face");
            // The host head's triangles in the plain model, by their place in the index buffer.
            let part = plain
                .name
                .split('+')
                .position(|s| s.eq_ignore_ascii_case(&stem))
                .unwrap();
            let range = plain.part_vertex_ranges()[part].clone();
            let at: Vec<usize> = plain
                .mesh
                .indices
                .as_chunks::<3>()
                .0
                .iter()
                .enumerate()
                .filter(|(_, t)| t.iter().all(|v| range.contains(&(*v as usize))))
                .map(|(k, _)| k)
                .collect();
            let tris: Vec<[u32; 3]> = at
                .iter()
                .map(|k| plain.mesh.indices.as_chunks::<3>().0[*k])
                .collect();
            // The renderer's own set: the layers and their ring, and for a head that comes
            // through its hair (FACE-02-43) every hair piece and elsewhere the layers alone.
            let treated = face.hair_cover > 0;
            let layer = face_head::hair_triangles(&plain.mesh.vertices, &tris, treated);
            let (before, after) = measure_pieces(&plain, &headed, &assets[&stem].0, &tris);
            let hidden_hair = face_head::hair_pieces(&plain.mesh.vertices, &tris)
                .iter()
                .enumerate()
                .filter(|(local, hair)| {
                    **hair && headed.mesh.indices.as_chunks::<3>().0[at[*local]] != tris[*local]
                })
                .count();
            eprintln!(
                "HAIR-PIECES {stem}: {} cover triangles; asset through {} (deepest {:.1} mm); drawn through {} (deepest {:.1} mm); hair-piece triangles hidden {hidden_hair}",
                face.hair_cover,
                before.0,
                before.1 * 1000.0,
                after.0,
                after.1 * 1000.0
            );
            if treated {
                assert_eq!(after.0, 0, "{stem}: the head comes through its hair");
                assert_eq!(hidden_hair, 0, "{stem}: a hair piece lost a triangle");
                treated_heads.insert(stem.trim_start_matches("figure_hero_").to_string());
            } else {
                assert_eq!(before.0, 0, "{stem}: comes through its hair, untreated");
            }

            let list = &assets[&stem].1;
            let (mut n_layers, mut n_listed, mut n_lost) = (0, 0, 0);
            let mut lost_tris: Vec<[u32; 3]> = Vec::new();
            for (local, is_layer) in layer.iter().enumerate() {
                if !*is_layer {
                    continue;
                }
                n_layers += 1;
                let l = u32::try_from(local).unwrap();
                if list
                    .iter()
                    .any(|[_, first, count]| l >= *first && l < first + count)
                {
                    n_listed += 1;
                }
                let k = at[local];
                if headed.mesh.indices.as_chunks::<3>().0[k] != tris[local] {
                    n_lost += 1;
                    lost_tris.push(tris[local]);
                }
            }
            // Facepolish79: a layer triangle may be lost only as a jaw rider - hide-listed,
            // within the rider distance of the modelled skin in bind space over skin that
            // moves (hidden by the rider pass in `append`, FACE-02-50). Every other lost
            // layer is hair vanishing while the head shows.
            let mut n_riders = 0usize;
            if !lost_tris.is_empty() {
                n_riders = count_jaw_riders(&headed, face, &lost_tris);
            }
            eprintln!(
                "HAIR {stem}: {n_layers} layer triangles of {}; {n_listed} on the asset's hide list; {n_lost} lost while talking ({n_riders} of them jaw riders)",
                tris.len()
            );
            assert_eq!(
                n_lost,
                n_riders,
                "{stem}: {} layer triangles lost that are not jaw riders",
                n_lost - n_riders
            );
            heads += 1;
            layers_total += n_layers;
            listed_layers += n_listed;
            lost += n_lost - n_riders;
        }
    }
    eprintln!("HAIR total: {heads} heads, {layers_total} layer triangles, {listed_layers} on the lists, {lost} lost");
    assert!(heads >= 20, "the avatar heads were measured ({heads})");
    assert!(
        layers_total > 0,
        "the heads have hair that hangs over the face"
    );
    assert_eq!(lost, 0, "no hair triangle may vanish while the head shows");
    eprintln!("HAIR treated {}: {treated_heads:?}", treated_heads.len());
    let pinned: std::collections::BTreeSet<String> =
        TREATED.iter().map(|s| s.to_string()).collect();
    assert_eq!(treated_heads, pinned, "the treated heads changed");
}
