// SPDX-License-Identifier: GPL-3.0-or-later
//! One review sheet per head as the game draws it (lane face166, ours): the shipped head and the
//! modelled one at rest from the front, three quarters and the side, the blink and the open jaw,
//! through `sf_render::face_head`'s own load path (rest fit, repaint, hidden triangles), so the
//! run-time rules are in the picture. A tool, not a gate: `face_sheet <heads folder|-> <out_dir>
//! <stem>...` with `SPELLFORCE_INSTALL` and `OPENFORCE_GAMEDATA` (`-`: the game folder's own
//! `faces/heads`). Prints, per head and face region, the modelled skin's paint against the
//! shipped paint at the same pixels of the unlit front view: the brightness ratio and the mean
//! difference per channel.
//!
//! A head cut out of its own model (FACE-02-72) is measured against that model as well: at rest,
//! pixel by pixel, where its triangles were split and everywhere else, and over the figure's clips
//! how far its skin leaves the model's. `FACE_SHEET_JAW=0.51` opens the jaw only that far (the
//! widest the game does).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    clippy::too_many_arguments,
    clippy::needless_range_loop,
    clippy::type_complexity
)]

use sf_face::head_asset::{read_glb, HeadAsset, Hide, PartKind};
use sf_render::face_head::cut::HeadCut;
use sf_render::face_head::{FaceHead, HeadHide, HeadInput, HeadPartInput, HeadPartKind};
use sf_render::face_morph::MorphEntry;
use sf_render::math::Mat4;
use sf_render::scene::Vertex;
use sf_render::{Art, FigureModel, Recipe, RestPose};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// Morph targets as entries per vertex (`n` of them).
fn morph_entries(targets: &[sf_face::head_asset::HeadTarget], n: usize) -> Vec<Vec<MorphEntry>> {
    let mut out: Vec<Vec<MorphEntry>> = vec![Vec::new(); n];
    for t in targets {
        for d in &t.deltas {
            if let Some(list) = out.get_mut(d.vertex as usize) {
                list.push(MorphEntry {
                    shape: t.shape as u32,
                    position: d.position,
                    normal: d.normal,
                });
            }
        }
    }
    out
}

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
            let morph = morph_entries(&p.targets, p.positions.len());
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
        cut: asset.cut.map(|c| sf_render::face_head::cut::HeadCut {
            host_hash: c.host_hash,
            jaw: sf_face::synth::shape_index("jawOpen").unwrap_or(0) as u32,
            skins: c
                .skins
                .into_iter()
                .map(|s| sf_render::face_head::cut::CutSkin {
                    submesh: s.submesh,
                    corners: s
                        .corners
                        .iter()
                        .map(|c| (c.triangle, c.weights()))
                        .collect(),
                    morph: morph_entries(&s.targets, s.corners.len()),
                    indices: s.indices,
                })
                .collect(),
        }),
        textures: asset
            .textures
            .into_iter()
            .map(|t| (t.width, t.height, t.rgba))
            .collect(),
        targets: sf_face::synth::N_SHAPES as u32,
    }
}

/// One picture's side, pixels.
const SIZE: usize = 400;

/// Where the face is, in the posed figure's space (`x` forward, `y` up, `z` across).
#[derive(Clone, Copy)]
struct Place {
    eyes: [f32; 3],
    mouth: [f32; 3],
    /// Half the distance between the eyes.
    apart: f32,
}

struct View {
    rgb: Vec<u8>,
    paint: Vec<[f32; 3]>,
    /// The triangle a pixel shows, counted over the index list.
    triangle: Vec<u32>,
    /// The head part a pixel shows (`None`: the shipped mesh, or nothing).
    kind: Vec<Option<HeadPartKind>>,
    covered: Vec<bool>,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let usage = "face_sheet <heads folder|-> <out_dir> <stem>...";
    let heads = args.next().expect(usage);
    let out = PathBuf::from(args.next().expect(usage));
    std::fs::create_dir_all(&out).unwrap();
    let install = PathBuf::from(std::env::var_os("SPELLFORCE_INSTALL").expect("install"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    sf_render::hd_models::set_hd_models(true);
    let gamedata = sf_assets::GamedataDir::resolve_shard().expect("game folder");
    art.set_curated_textures(Some(gamedata.clone()));
    sf_render::hd_models::set_gamedata_dir(gamedata.clone());
    let sources = gamedata.sources();
    let dir = heads.clone();
    let read = move |s: &str| {
        let file = format!("{}.glb", s.to_ascii_lowercase());
        let bytes = if dir == "-" {
            sources.read(&format!("faces/heads/{file}"))
        } else {
            std::fs::read(PathBuf::from(&dir).join(file)).ok()
        }?;
        read_glb(&bytes).ok().map(|a| Arc::new(head_input(a)))
    };
    sf_render::face_head::set_provider(read.clone());
    sf_render::face_head::set_loading(sf_render::face_head::HeadLoading::OnRequest);
    for stem in args {
        let input = read(&stem);
        let cut = input.as_ref().and_then(|h| h.cut.clone());
        let hide = input.as_ref().map(|h| h.hide.clone());
        match sheet(&art, &stem, cut.as_ref(), hide.as_ref()) {
            Ok((rgb, text)) => {
                save(&out.join(format!("{stem}.png")), &rgb, SIZE * 4, SIZE * 2);
                println!("{stem}: {text}");
            }
            Err(why) => println!("{stem}: no sheet ({why})"),
        }
    }
}

/// The figure library a mesh is moved by: that of a unit that wears it.
fn animset_of(art: &Art, stem: &str) -> String {
    if stem.starts_with("figure_hero") {
        return "figure_hero_male".into();
    }
    let recipes = (1..=u16::MAX).filter_map(|u| art.recipe(u));
    let mut wears = recipes.filter(|r| r.meshes.iter().any(|m| m == stem));
    wears.next().map(|r| r.animset).unwrap_or_default()
}

fn sheet(
    art: &Art,
    stem: &str,
    cut: Option<&HeadCut>,
    hide: Option<&HeadHide>,
) -> Result<(Vec<u8>, String), String> {
    let recipe = Recipe {
        meshes: vec![stem.to_string()],
        animset: cut.map(|_| animset_of(art, stem)).unwrap_or_default(),
        attachments: Vec::new(),
        carry: Vec::new(),
        grip: Default::default(),
        body_scale: 100,
        select_size: 100,
        additional_skins: false,
    };
    let model = sf_render::face_head::with_heads(|| FigureModel::load(art, &recipe))
        .map_err(|e| e.to_string())?;
    let head = model.face_head().ok_or("no head asset")?.clone();
    let n = sf_face::synth::N_SHAPES;
    let shape = |list: &[(&str, f32)]| {
        let mut w = vec![0.0f32; n];
        for (name, x) in list {
            let i = sf_face::synth::SHAPES.iter().position(|s| s == name);
            w[i.expect("a shape")] = *x;
        }
        model.pose_face(None, 0.0, 0.0, &w)
    };
    let plain = model.pose(None, 0.0, 0.0);
    let rest = shape(&[]);
    let at = place(&model, &head, &rest).ok_or("no eyes or mouth")?;
    let textures = textures_of(&model);
    if let Some(dir) = std::env::var_os("FACE_SHEET_MESH").map(PathBuf::from) {
        dump_mesh(&dir, stem, &model, &head, &plain, &rest);
        let mut poses = vec![("plain", plain.clone()), ("rest", rest.clone())];
        poses.extend(
            sf_face::synth::SHAPES
                .iter()
                .map(|s| (*s, shape(&[(s, 1.0)]))),
        );
        dump_poses(&dir, stem, &model, &head, &textures, &poses);
        return Err("mesh written".into());
    }
    if let Some(dir) = std::env::var_os("FACE_SHEET_PARTS").map(PathBuf::from) {
        dump_parts(&dir, stem, &model, &head, &textures);
    }
    let opaque = stem.contains("ghost");
    // The teeth and the mouth in the game's own light: in shadow until the jaw opens.
    let lit = |v: &[Vertex], yaw: f32, open: f32| {
        let light = head.morph.interior_light(open);
        draw(&model, &head, &textures, v, at, yaw, light, opaque)
    };
    let view = |v: &[Vertex], yaw: f32| lit(v, yaw, 0.0);
    let (a, b) = (view(&plain, 0.0), view(&rest, 0.0));
    let mut text = regions(&a, &b, at);
    let pocket = pocket_rows(&model, &head, &rest);
    let jaw051 = shape(&[("jawOpen", 0.51)]);
    let jaw051_view = lit(&jaw051, 0.0, 0.51);
    let jaw100 = shape(&[("jawOpen", 1.0)]);
    let jaw100_view = lit(&jaw100, 0.0, 1.0);
    let blink = shape(&[("eyeBlink_L", 1.0), ("eyeBlink_R", 1.0)]);
    let closed_view = lit(&blink, 0.0, 0.0);
    if let Some(cut) = cut {
        let bare = FigureModel::load(art, &recipe).map_err(|e| e.to_string())?;
        if bare.face_head().is_some() {
            return Err("the model without its head has one".into());
        }
        let rest_lip = pocket
            .as_ref()
            .map(|(top, _)| top.clone())
            .unwrap_or_default();
        let open_text = small_openings(stem, &jaw051_view);
        let (s51, w51, p51) = strands(&jaw051_view);
        let (s100, w100, p100) = strands(&jaw100_view);
        let strand_ok = s51 < 3 && s100 < 3;
        let strand_text = format!(
            "strand {}: jaw 0.51 {s51} rows ({p51} px, widest {w51}), jaw 1.00 {s100} rows ({p100} px, widest {w100})",
            status(strand_ok, stem, "strand")
        );
        let (ew, ep, el) = eye_whites(&closed_view);
        let eye_text = format!(
            "eye-white {}: {ew} px in {ep} patches (largest {el}) outside the closed lid within 6 px",
            status(ew == 0, stem, "eye-white")
        );
        text = format!(
            "{}; {}; {}; {}; {}",
            at_rest(stem, &bare, &model, &head, &rest, at, &rest_lip, opaque),
            in_motion(&bare, &model, &head, cut, hide, at),
            open_text,
            strand_text,
            eye_text
        );
    }
    let open = std::env::var("FACE_SHEET_JAW").ok();
    let open = open.map_or(1.0, |x| {
        x.parse::<f32>().expect("FACE_SHEET_JAW is a number")
    });
    let jaw = shape(&[("jawOpen", open)]);
    let cells = [
        a.rgb,
        view(&plain, 45.0).rgb,
        view(&plain, 90.0).rgb,
        view(&blink, 0.0).rgb,
        b.rgb,
        view(&rest, 45.0).rgb,
        view(&rest, 90.0).rgb,
        lit(&jaw, 20.0, open).rgb,
    ];
    let mut rgb = vec![0u8; SIZE * 4 * SIZE * 2 * 3];
    for (i, c) in cells.iter().enumerate() {
        for y in 0..SIZE {
            let to = ((i / 4 * SIZE + y) * SIZE * 4 + i % 4 * SIZE) * 3;
            rgb[to..to + SIZE * 3].copy_from_slice(&c[y * SIZE * 3..(y + 1) * SIZE * 3]);
        }
    }
    if let Some(dir) = std::env::var_os("FACE_SHEET_STATES_DIR") {
        // The four states of the review contact sheet: rest, jaw 0.51, jaw 1.00, closed eyes.
        let dir = PathBuf::from(dir);
        std::fs::create_dir_all(&dir).unwrap();
        let states = [
            lit(&rest, 0.0, 0.0).rgb,
            jaw051_view.rgb.clone(),
            jaw100_view.rgb.clone(),
            closed_view.rgb.clone(),
        ];
        let mut state = vec![0u8; SIZE * 2 * SIZE * 2 * 3];
        for (i, c) in states.iter().enumerate() {
            for y in 0..SIZE {
                let to = ((i / 2 * SIZE + y) * SIZE * 2 + i % 2 * SIZE) * 3;
                state[to..to + SIZE * 3].copy_from_slice(&c[y * SIZE * 3..(y + 1) * SIZE * 3]);
            }
        }
        save(
            &dir.join(format!("{stem}_states.png")),
            &state,
            SIZE * 2,
            SIZE * 2,
        );
    }
    Ok((rgb, text))
}

type Texels = Option<(u32, u32, Vec<u8>)>;

fn textures_of(model: &FigureModel) -> Vec<Texels> {
    let texels = |t: &sf_render::scene::TextureData| {
        let px = t.texels().ok()?.into_owned();
        Some((t.width, t.height, px))
    };
    model.textures.iter().map(texels).collect()
}

/// `OK`, `APPROVED (reason)` or `FAIL`: a finding the lead approved for this head alone
/// (`sf_face::approvals`), never a widened limit.
fn status(good: bool, stem: &str, gate: &str) -> String {
    if good {
        "OK".to_string()
    } else if let Some(reason) = sf_face::approvals::reason(stem, gate) {
        format!("APPROVED ({reason})")
    } else {
        "FAIL".to_string()
    }
}

/// The head at rest against its model without a head (FACE-02-72): at most 2 of 255 steps a
/// channel where a triangle was split, nothing anywhere else, the same silhouette; the texture
/// is sampled bilinearly as the graphics card samples it. A pixel over 2 that remains is real
/// (the cut head shows the mouth's inside, dimmed, at the closed lip line where the shipped
/// model has skin there).
fn at_rest(
    stem: &str,
    bare: &FigureModel,
    model: &FigureModel,
    head: &FaceHead,
    rest: &[Vertex],
    at: Place,
    pocket: &[[f32; 3]],
    opaque: bool,
) -> String {
    let plain = bare.pose(None, 0.0, 0.0);
    let key = |m: &FigureModel, v: &[Vertex], t: u32| {
        let at = t as usize * 3;
        let c = [0, 1, 2].map(|k| v[m.mesh.indices[at + k] as usize].position);
        let mut c = c.map(|p| p.map(f32::to_bits));
        c.sort_unstable();
        c
    };
    let all = |m: &FigureModel, v: &[Vertex]| -> HashSet<[[u32; 3]; 3]> {
        let drawn = m.mesh.submeshes.iter().flat_map(|s| {
            let first = (s.first_index / 3) as u32;
            first..first + (s.index_count / 3) as u32
        });
        drawn.map(|t| key(m, v, t)).collect()
    };
    let (before, after) = (all(bare, &plain), all(model, rest));
    let (plain_px, head_px) = (textures_of(bare), textures_of(model));
    // Pixels, those that differ, those over the limit, the largest step: split, elsewhere.
    let mut found = [[0usize; 4]; 2];
    let mut beyond_lip = 0usize;
    let mut outline = 0usize;
    let mut max_patch = 0usize;
    let mut patch_count = 0usize;
    let half = half_of(at);
    for yaw in [0.0, 20.0, 45.0, 90.0] {
        let a = draw(bare, head, &plain_px, &plain, at, yaw, 0.0, opaque);
        let light = head.morph.interior_light(0.0);
        let b = draw(model, head, &head_px, rest, at, yaw, light, opaque);
        let lip: Vec<(f32, f32)> = pocket
            .iter()
            .map(|p| project_point(*p, yaw, at, half))
            .collect();
        let mut bad = vec![false; SIZE * SIZE];
        for o in 0..SIZE * SIZE {
            if a.covered[o] != b.covered[o] {
                outline += 1;
                bad[o] = true;
                continue;
            }
            if !a.covered[o] {
                continue;
            }
            let split = !after.contains(&key(bare, &plain, a.triangle[o]))
                || !before.contains(&key(model, rest, b.triangle[o]));
            let step = (o * 3..o * 3 + 3).map(|i| a.rgb[i].abs_diff(b.rgb[i]));
            let step = usize::from(step.max().unwrap_or(0));
            let limit = if split { 2 } else { 0 };
            let f = &mut found[usize::from(!split)];
            f[0] += 1;
            f[1] += usize::from(step > 0);
            f[2] += usize::from(step > limit);
            f[3] = f[3].max(step);
            if split && step > limit {
                let x = (o % SIZE) as f32 + 0.5;
                let y = (o / SIZE) as f32 + 0.5;
                if !near_polyline(x, y, &lip, 1.5) {
                    beyond_lip += 1;
                    bad[o] = true;
                }
            }
        }
        // Connected patches of pixels beyond the lip line or on the outline (8-neighbour).
        let mut seen = vec![false; SIZE * SIZE];
        for o in 0..SIZE * SIZE {
            if !bad[o] || seen[o] {
                continue;
            }
            let mut stack = vec![o];
            seen[o] = true;
            let mut n = 0usize;
            while let Some(k) = stack.pop() {
                n += 1;
                let x = (k % SIZE) as i32;
                let y = (k / SIZE) as i32;
                for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let nx = x + dx;
                        let ny = y + dy;
                        if nx < 0 || ny < 0 || nx >= SIZE as i32 || ny >= SIZE as i32 {
                            continue;
                        }
                        let j = ny as usize * SIZE + nx as usize;
                        if bad[j] && !seen[j] {
                            seen[j] = true;
                            stack.push(j);
                        }
                    }
                }
            }
            patch_count += 1;
            max_patch = max_patch.max(n);
        }
    }
    let [split, other] = found;
    let total_bad = beyond_lip + outline;
    let good = other[2] == 0 && total_bad <= 2 && max_patch <= 2;
    format!(
        "rest {}: split {} px, {} differ, {} by more than 2 ({beyond_lip} beyond lip line, {outline} outline; {patch_count} patches, largest {max_patch}), at most {}; elsewhere {} px, {} differ, at most {}",
        status(good, stem, "rest"),
        split[0], split[1], split[2], split[3], other[0], other[1], other[3]
    )
}

/// The mouth pocket's first and last rows: the upper and lower lip rims. The pocket
/// primitive is the Mouth part of 17 rows of the same width and contiguous vertices.
fn pocket_rows(
    model: &FigureModel,
    head: &FaceHead,
    verts: &[Vertex],
) -> Option<(Vec<[f32; 3]>, Vec<[f32; 3]>)> {
    for s in &model.mesh.submeshes {
        let kind = head
            .part_materials
            .iter()
            .find(|(m, _)| *m == s.material)
            .map(|(_, k)| *k);
        if kind != Some(HeadPartKind::Mouth) {
            continue;
        }
        let idx = &model.mesh.indices[s.first_index..s.first_index + s.index_count];
        let mut used = idx.to_vec();
        used.sort_unstable();
        used.dedup();
        if used.len() < 34 || !used.len().is_multiple_of(17) {
            continue;
        }
        let first = used[0] as usize;
        if used.last().copied().unwrap_or(0) as usize + 1 - first != used.len() {
            continue;
        }
        let n = used.len() / 17;
        if first + 17 * n > verts.len() {
            continue;
        }
        let top: Vec<[f32; 3]> = verts[first..first + n].iter().map(|v| v.position).collect();
        let bottom: Vec<[f32; 3]> = verts[first + 16 * n..first + 17 * n]
            .iter()
            .map(|v| v.position)
            .collect();
        return Some((top, bottom));
    }
    None
}

/// The screen position of a point in draw's front-view camera.
fn project_point(p: [f32; 3], yaw: f32, at: Place, half: f32) -> (f32, f32) {
    let (sin, cos) = yaw.to_radians().sin_cos();
    let pivot = [
        at.eyes[0] - if zoom().is_some() { 0.0 } else { 0.5 * half },
        at.eyes[2],
    ];
    let down = zoom().unwrap_or(0.4);
    let cy = (1.0 - down) * at.eyes[1] + down * at.mouth[1];
    let (x, z) = (p[0] - pivot[0], p[2] - pivot[1]);
    let q2 = x * sin + z * cos;
    (
        (q2 / half * 0.5 + 0.5) * SIZE as f32,
        ((cy - p[1]) / half * 0.5 + 0.5) * SIZE as f32,
    )
}

fn near_polyline(x: f32, y: f32, poly: &[(f32, f32)], tol: f32) -> bool {
    if poly.len() == 1 {
        return (poly[0].0 - x).powi(2) + (poly[0].1 - y).powi(2) <= tol * tol;
    }
    for w in poly.windows(2) {
        let (ax, ay) = w[0];
        let (bx, by) = w[1];
        let dx = bx - ax;
        let dy = by - ay;
        let t = if dx * dx + dy * dy < 1e-12 {
            0.0
        } else {
            (((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0)
        };
        let px = ax + t * dx;
        let py = ay + t * dy;
        if (px - x).powi(2) + (py - y).powi(2) <= tol * tol {
            return true;
        }
    }
    false
}

/// Skin runs narrower than 5 px with mouth opening on both sides in the same row, over 3 or
/// more rows: a thin skin strand hanging across the open mouth (teeth are not opening and never
/// count as skin).
fn strands(v: &View) -> (usize, usize, usize) {
    let is_skin = |o: usize| v.covered[o] && matches!(v.kind[o], None | Some(HeadPartKind::Skin));
    let is_open = |o: usize| matches!(v.kind[o], Some(HeadPartKind::Mouth));
    let (mut rows, mut widest, mut px) = (0usize, 0usize, 0usize);
    for y in 0..SIZE {
        let mut any = false;
        let mut x = 0;
        while x < SIZE {
            if !is_skin(y * SIZE + x) {
                x += 1;
                continue;
            }
            let start = x;
            while x < SIZE && is_skin(y * SIZE + x) {
                x += 1;
            }
            let end = x;
            let w = end - start;
            if w < 5 {
                let left = (0..start).any(|xx| is_open(y * SIZE + xx));
                let right = (end..SIZE).any(|xx| is_open(y * SIZE + xx));
                if left && right {
                    any = true;
                    px += w;
                    widest = widest.max(w);
                }
            }
        }
        if any {
            rows += 1;
        }
    }
    (rows, widest, px)
}

/// Bright near-white pixels outside the closed lid and within 6 px of it (painted eye white
/// left uncovered beside the lids at eyeBlink 1).
fn eye_whites(v: &View) -> (usize, usize, usize) {
    let mut lid = vec![false; SIZE * SIZE];
    let mut any_lid = false;
    for o in 0..SIZE * SIZE {
        if v.covered[o] && v.kind[o] == Some(HeadPartKind::Lid) {
            lid[o] = true;
            any_lid = true;
        }
    }
    if !any_lid {
        return (0, 0, 0);
    }
    let mut near = vec![false; SIZE * SIZE];
    for o in 0..SIZE * SIZE {
        if !lid[o] {
            continue;
        }
        let x = (o % SIZE) as i32;
        let y = (o / SIZE) as i32;
        for dy in -6..=6 {
            for dx in -6..=6 {
                if dx * dx + dy * dy > 36 {
                    continue;
                }
                let nx = x + dx;
                let ny = y + dy;
                if nx < 0 || ny < 0 || nx >= SIZE as i32 || ny >= SIZE as i32 {
                    continue;
                }
                near[ny as usize * SIZE + nx as usize] = true;
            }
        }
    }
    let mut white = vec![false; SIZE * SIZE];
    for o in 0..SIZE * SIZE {
        if !near[o] || lid[o] || !v.covered[o] {
            continue;
        }
        let (r, g, b) = (v.rgb[o * 3], v.rgb[o * 3 + 1], v.rgb[o * 3 + 2]);
        let mn = r.min(g).min(b);
        let mx = r.max(g).max(b);
        if mn >= 150 && mx - mn <= 40 {
            white[o] = true;
        }
    }
    let mut seen = vec![false; SIZE * SIZE];
    let (mut count, mut patches, mut largest) = (0usize, 0usize, 0usize);
    for o in 0..SIZE * SIZE {
        if !white[o] || seen[o] {
            continue;
        }
        let mut stack = vec![o];
        seen[o] = true;
        let mut n = 0usize;
        while let Some(k) = stack.pop() {
            n += 1;
            let x = (k % SIZE) as i32;
            let y = (k / SIZE) as i32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= SIZE as i32 || ny >= SIZE as i32 {
                        continue;
                    }
                    let j = ny as usize * SIZE + nx as usize;
                    if white[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        count += n;
        patches += 1;
        largest = largest.max(n);
    }
    (count, patches, largest)
}

/// At jaw 0.51 no pocket or teeth pixel may lie outside the mouth's own connected opening: the
/// largest connected component of Mouth/Teeth pixels seen from the front. Any other component is
/// a leak through the skin (a patch above a lip corner, a dot under a moustache, a strand's
/// pocket behind it).
fn small_openings(stem: &str, v: &View) -> String {
    let mut mouth = vec![false; SIZE * SIZE];
    let mut total = 0usize;
    for (o, k) in v.kind.iter().enumerate() {
        if matches!(k, Some(HeadPartKind::Mouth | HeadPartKind::Teeth)) {
            mouth[o] = true;
            total += 1;
        }
    }
    let mut seen = vec![false; SIZE * SIZE];
    let mut comps: Vec<(usize, usize, usize)> = Vec::new();
    for o in 0..SIZE * SIZE {
        if !mouth[o] || seen[o] {
            continue;
        }
        let mut stack = vec![o];
        seen[o] = true;
        let mut n = 0usize;
        let mut sx = 0usize;
        let mut sy = 0usize;
        while let Some(k) = stack.pop() {
            n += 1;
            sx += k % SIZE;
            sy += k / SIZE;
            let x = (k % SIZE) as i32;
            let y = (k / SIZE) as i32;
            for dy in -1..=1 {
                for dx in -1..=1 {
                    if dx == 0 && dy == 0 {
                        continue;
                    }
                    let nx = x + dx;
                    let ny = y + dy;
                    if nx < 0 || ny < 0 || nx >= SIZE as i32 || ny >= SIZE as i32 {
                        continue;
                    }
                    let j = ny as usize * SIZE + nx as usize;
                    if mouth[j] && !seen[j] {
                        seen[j] = true;
                        stack.push(j);
                    }
                }
            }
        }
        comps.push((n, sx / n, sy / n));
    }
    comps.sort_unstable_by_key(|c| std::cmp::Reverse(c.0));
    let largest = comps.first().map_or(0, |c| c.0);
    let outside = total - largest;
    let extra_largest = comps.get(1).map_or(0, |c| c.0);
    let ok = outside <= 2 && extra_largest <= 2;
    format!(
        "open {}: mouth {total} px in {} components, outside {outside} px (largest {largest}, largest outside {extra_largest})",
        status(ok, stem, "open"),
        comps.len()
    )
}

/// How far the head's skin leaves its host while the figure moves (FACE-02-72, ruling B): at the
/// border to the staying host skin the limit is 0.05 mm in the clips a speaking figure plays (no
/// split point on a border edge, or it is posed from the edge's two ends); inside the face the
/// way against the flat host triangle is only reported, with the largest angle between the
/// posing skin's normal and the host triangle's interpolated normal.
fn in_motion(
    bare: &FigureModel,
    model: &FigureModel,
    head: &FaceHead,
    cut: &HeadCut,
    hide: Option<&HeadHide>,
    at: Place,
) -> String {
    const STEPS: usize = 12;
    let still = vec![0.0f32; sf_face::synth::N_SHAPES];
    // The cut skin's corners in the order the head holds them (global vertex = first + i).
    let mut corners: Vec<(usize, u32, [f32; 3])> = Vec::new();
    for (si, skin) in cut.skins.iter().enumerate() {
        for (t, w) in &skin.corners {
            corners.push((si, *t, *w));
        }
    }
    let n = corners.len();
    // Which host triangles the head replaces, per submesh; the border edges between a hidden
    // triangle and a staying host triangle; and the skin corners that lie on such an edge.
    let mut hidden_by_sub: Vec<Vec<bool>> = Vec::new();
    for skin in &cut.skins {
        let sm = &bare.mesh.submeshes[skin.submesh as usize];
        hidden_by_sub.push(vec![false; sm.index_count / 3]);
    }
    if let Some(HeadHide::Triangles { ranges, .. }) = hide {
        for [sub, first, count] in ranges {
            if let Some(h) = hidden_by_sub.get_mut(*sub as usize) {
                for t in *first as usize..(*first as usize + *count as usize).min(h.len()) {
                    h[t] = true;
                }
            }
        }
    }
    let mut border_hidden =
        vec![std::collections::HashMap::<u32, [bool; 2]>::new(); cut.skins.len()];
    for (si, skin) in cut.skins.iter().enumerate() {
        let sm = &bare.mesh.submeshes[skin.submesh as usize];
        let tris = &bare.mesh.indices[sm.first_index..sm.first_index + sm.index_count];
        for (t, tri) in tris.chunks(3).enumerate() {
            let hidden = hidden_by_sub[si][t];
            for k in 0..3 {
                let (a, b) = (tri[k], tri[(k + 1) % 3]);
                let key = a.min(b) << 16 | a.max(b);
                let e = border_hidden[si].entry(key).or_insert([false, false]);
                e[usize::from(hidden)] = true;
            }
        }
    }
    let mut border = vec![false; n];
    {
        let mut i = 0usize;
        for (si, skin) in cut.skins.iter().enumerate() {
            let sm = &bare.mesh.submeshes[skin.submesh as usize];
            let tris = &bare.mesh.indices[sm.first_index..sm.first_index + sm.index_count];
            for (t, w) in &skin.corners {
                let tri = &tris[*t as usize * 3..*t as usize * 3 + 3];
                for k in 0..3 {
                    let l = (k + 1) % 3;
                    let (a, b) = (tri[k], tri[l]);
                    let key = a.min(b) << 16 | a.max(b);
                    let edge = border_hidden[si]
                        .get(&key)
                        .copied()
                        .unwrap_or([false, false]);
                    if edge[0] && edge[1] && w[k] + w[l] >= 1.0 - 1e-4 {
                        border[i] = true;
                    }
                }
                i += 1;
            }
        }
    }
    let border_n = border.iter().filter(|b| **b).count();
    let (mut calm_border, mut calm_border_clip) = (0.0f32, String::from("-"));
    let (mut any_border, mut any_border_clip) = (0.0f32, String::from("-"));
    let (mut calm_inside, mut calm_inside_clip) = (0.0f32, String::from("-"));
    let (mut any_inside, mut any_inside_clip) = (0.0f32, String::from("-"));
    let (mut angle_worst, mut angle_clip) = (0.0f32, String::from("-"));
    let kinds = model.clip_kinds();
    for kind in &kinds {
        let name = format!("{kind:?}");
        let calm = ["Idle", "Talk", "Special"]
            .iter()
            .any(|k| name.starts_with(k));
        let length = model.clip_duration(*kind).unwrap_or(0.0);
        for i in 0..=STEPS {
            let t = length * i as f32 / STEPS as f32;
            let on = bare.pose(Some(*kind), t, 0.0);
            let has = model.pose_face(Some(*kind), t, 0.0, &still);
            let mut v = head.first_vertex as usize;
            let mut c = 0usize;
            for skin in &cut.skins {
                let first = bare.mesh.submeshes[skin.submesh as usize].first_index;
                for (t, w) in &skin.corners {
                    let idx =
                        [0, 1, 2].map(|k| bare.mesh.indices[first + *t as usize * 3 + k] as usize);
                    let p = idx.map(|k| on[k].position);
                    let far = [0, 1, 2]
                        .map(|a| (0..3).map(|k| w[k] * p[k][a]).sum::<f32>() - has[v].position[a]);
                    let far = far.iter().map(|x| x * x).sum::<f32>().sqrt() * 1000.0;
                    if border[c] {
                        if calm && far > calm_border {
                            calm_border = far;
                            calm_border_clip = name.clone();
                        }
                        if far > any_border {
                            any_border = far;
                            any_border_clip = name.clone();
                        }
                    } else {
                        if calm && far > calm_inside {
                            calm_inside = far;
                            calm_inside_clip = name.clone();
                        }
                        if far > any_inside {
                            any_inside = far;
                            any_inside_clip = name.clone();
                        }
                    }
                    let mut hn = [0.0f32; 3];
                    for k in 0..3 {
                        for a in 0..3 {
                            hn[a] += w[k] * on[idx[k]].normal[a];
                        }
                    }
                    let mut head_n = has[v].normal;
                    let hl = hn.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
                    let hl2 = head_n.iter().map(|x| x * x).sum::<f32>().sqrt().max(1e-9);
                    let dot: f32 = (0..3).map(|a| hn[a] / hl * head_n[a] / hl2).sum();
                    let angle = dot.clamp(-1.0, 1.0).acos().to_degrees();
                    let _ = &mut head_n;
                    if angle > angle_worst {
                        angle_worst = angle;
                        angle_clip = name.clone();
                    }
                    v += 1;
                    c += 1;
                }
            }
        }
    }
    let verdict = match kinds.len() {
        0 => "NOT MEASURED (no clips)",
        _ if calm_border <= 0.05 => "OK",
        _ => "FAIL",
    };
    let text = format!(
        "bones {verdict}: border {:.4} mm calm ({}), {:.4} mm any ({}); inside reported: way {:.4} mm calm ({}), {:.4} mm any ({}), normal angle {:.3} deg ({}); {n} skin corners, {border_n} on the border",
        calm_border,
        calm_border_clip,
        any_border,
        any_border_clip,
        calm_inside,
        calm_inside_clip,
        any_inside,
        any_inside_clip,
        angle_worst,
        angle_clip
    );
    let mut text = text;
    // The renderer's own pose (the GPU rule on the CPU) against pose_face, for one clip and two
    // weight sets: same clip time, same normalising of weights.
    if let Some(kind) = kinds
        .iter()
        .copied()
        .find(|k| format!("{k:?}").starts_with("Idle"))
        .or_else(|| kinds.first().copied())
    {
        let length = model.clip_duration(kind).unwrap_or(0.0);
        let t = length * 0.25;
        let mut weights = still.clone();
        if let Some(k) = sf_face::synth::SHAPES.iter().position(|s| *s == "jawOpen") {
            weights[k] = 0.5;
        }
        let mut checks = Vec::new();
        for w in [still.clone(), weights] {
            let face = sf_render::face_morph::FaceDraw {
                morph: head.morph.clone(),
                weights: w.clone(),
                mouth_open: 0.0,
                blink: [0.0, 0.0],
            };
            let gpu = model
                .skin_pose(Some((kind, t)), None, 0.0, None, RestPose::default())
                .map(|p| p.cpu_vertices_with_face(Some(&face)));
            let cpu = model.pose_face(Some(kind), t, 0.0, &w);
            let diff = gpu.map_or(f32::INFINITY, |g| {
                g.iter()
                    .zip(&cpu)
                    .map(|(a, b)| {
                        let d = [0, 1, 2].map(|k| a.position[k] - b.position[k]);
                        (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
                    })
                    .fold(0.0f32, f32::max)
                    * 1000.0
            });
            checks.push(format!("{diff:.6}"));
        }
        text.push_str(&format!(
            "\n  pose check ({kind:?} at {t:.2} s): pose_face vs skin_pose CPU rule, max {}/{} mm",
            checks[0], checks[1]
        ));
    }
    let _ = at;
    text
}

/// `FACE_SHEET_MESH=<folder>`: the assembled mesh for a script: counts, then per vertex the
/// shipped pose's and the head pose's place and normal and the uv, then per triangle its corners,
/// material and part (-1 the shipped mesh, else the head part's index in drawing order).
fn dump_mesh(
    dir: &std::path::Path,
    stem: &str,
    model: &FigureModel,
    head: &FaceHead,
    plain: &[Vertex],
    rest: &[Vertex],
) {
    std::fs::create_dir_all(dir).unwrap();
    let mut out: Vec<u8> = Vec::new();
    let triangles: usize = model.mesh.submeshes.iter().map(|s| s.index_count / 3).sum();
    for n in [rest.len(), triangles] {
        out.extend((n as u32).to_le_bytes());
    }
    for (a, b) in plain.iter().zip(rest) {
        for x in [a.position, a.normal, b.position, b.normal].concat() {
            out.extend(x.to_le_bytes());
        }
        for x in b.uv {
            out.extend(x.to_le_bytes());
        }
    }
    for s in &model.mesh.submeshes {
        let part = head
            .part_materials
            .iter()
            .position(|(m, _)| *m == s.material)
            .map_or(-1i32, |p| p as i32);
        for t in model.mesh.indices[s.first_index..s.first_index + s.index_count].chunks(3) {
            for x in [
                t[0] as i32,
                t[1] as i32,
                t[2] as i32,
                s.material as i32,
                part,
            ] {
                out.extend(x.to_le_bytes());
            }
        }
    }
    std::fs::write(dir.join(format!("{stem}.mesh")), out).unwrap();
}

/// With `FACE_SHEET_MESH`: `<stem>.json` (poses, submeshes, materials), `<stem>.bin` (the uvs, the
/// indices, then per pose the places and normals) and every texture, for an offline renderer.
fn dump_poses(
    dir: &std::path::Path,
    stem: &str,
    model: &FigureModel,
    head: &FaceHead,
    textures: &[Option<(u32, u32, Vec<u8>)>],
    poses: &[(&str, Vec<Vertex>)],
) {
    let mut bin: Vec<u8> = Vec::new();
    for v in &poses[0].1 {
        bin.extend(v.uv.iter().flat_map(|x| x.to_le_bytes()));
    }
    for i in &model.mesh.indices {
        bin.extend(i.to_le_bytes());
    }
    for v in poses.iter().flat_map(|(_, p)| p) {
        for x in v.position.iter().chain(&v.normal) {
            bin.extend(x.to_le_bytes());
        }
    }
    std::fs::write(dir.join(format!("{stem}.bin")), bin).unwrap();
    let names: Vec<String> = poses.iter().map(|(n, _)| format!("\"{n}\"")).collect();
    let subs: Vec<String> = model
        .mesh
        .submeshes
        .iter()
        .map(|s| {
            let mat = &model.materials[s.material];
            let part = head
                .part_materials
                .iter()
                .find(|(m, _)| *m == s.material)
                .map_or("Shipped".to_string(), |(_, k)| format!("{k:?}"));
            let texture = mat.texture.map_or(-1, |t| t as i64);
            format!(
                "{{\"first\":{},\"count\":{},\"part\":\"{part}\",\"texture\":{texture},\"colour\":{:?},\"cut\":{},\"blend\":\"{:?}\"}}",
                s.first_index, s.index_count, mat.base_color, mat.blend.alpha_tested(), mat.blend
            )
        })
        .collect();
    let text = format!(
        "{{\"vertices\":{},\"indices\":{},\"poses\":[{}],\"submeshes\":[{}]}}",
        poses[0].1.len(),
        model.mesh.indices.len(),
        names.join(","),
        subs.join(",")
    );
    std::fs::write(dir.join(format!("{stem}.json")), text).unwrap();
    for (i, t) in textures.iter().enumerate() {
        let Some((w, h, px)) = t else { continue };
        let f = std::fs::File::create(dir.join(format!("{stem}_t{i}.png"))).unwrap();
        let mut enc = png::Encoder::new(std::io::BufWriter::new(f), *w, *h);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().unwrap().write_image_data(px).unwrap();
    }
}
/// `FACE_SHEET_PARTS=<folder>`: every head part's texture, and its size and tint in the log.
fn dump_parts(
    dir: &std::path::Path,
    stem: &str,
    model: &FigureModel,
    head: &FaceHead,
    textures: &[Option<(u32, u32, Vec<u8>)>],
) {
    std::fs::create_dir_all(dir).unwrap();
    for (i, (m, kind)) in head.part_materials.iter().enumerate() {
        let mat = &model.materials[*m];
        let n: usize = model
            .mesh
            .submeshes
            .iter()
            .filter(|s| s.material == *m)
            .map(|s| s.index_count / 3)
            .sum();
        println!(
            "{stem} part {i} {kind:?}: {n} triangles, tint {:?}, texture {:?}, blend {:?}",
            mat.base_color, mat.texture, mat.blend
        );
        if let Some(Some((w, h, px))) = mat.texture.and_then(|t| textures.get(t)) {
            let rgb: Vec<u8> = px
                .as_chunks::<4>()
                .0
                .iter()
                .flat_map(|c| [c[0], c[1], c[2]])
                .collect();
            save(
                &dir.join(format!("{stem}_{i}_{kind:?}.png")),
                &rgb,
                *w as usize,
                *h as usize,
            );
        }
    }
}

/// The eyes and the mouth, from the head's own parts. A cut head keeps its painted eyes: there
/// the lids say where they are, or, for a face that does not blink, a face's usual measures.
fn place(model: &FigureModel, head: &FaceHead, rest: &[Vertex]) -> Option<Place> {
    let of = |want: &[HeadPartKind]| -> Vec<[f32; 3]> {
        let mut v: Vec<u32> = Vec::new();
        for s in &model.mesh.submeshes {
            if head
                .part_materials
                .iter()
                .any(|(m, k)| *m == s.material && want.contains(k))
            {
                v.extend(&model.mesh.indices[s.first_index..s.first_index + s.index_count]);
            }
        }
        v.sort_unstable();
        v.dedup();
        v.iter().map(|i| rest[*i as usize].position).collect()
    };
    let mean = |p: &[[f32; 3]]| -> Option<[f32; 3]> {
        (!p.is_empty())
            .then(|| [0, 1, 2].map(|k| p.iter().map(|q| q[k]).sum::<f32>() / p.len() as f32))
    };
    let first = |kinds: &[HeadPartKind]| {
        let mut all = kinds.iter().map(|k| of(&[*k]));
        all.find(|p| !p.is_empty()).unwrap_or_default()
    };
    let eye = first(&[HeadPartKind::Eye, HeadPartKind::Lid]);
    let mouth = mean(&first(&[HeadPartKind::Teeth, HeadPartKind::Mouth]));
    let Some(eyes) = mean(&eye) else {
        let mouth = mouth?;
        return Some(Place {
            eyes: [mouth[0], mouth[1] + 0.07, mouth[2]],
            mouth,
            apart: 0.032,
        });
    };
    let mouth = mouth.unwrap_or(eyes);
    let left: Vec<_> = eye.iter().copied().filter(|p| p[2] < eyes[2]).collect();
    let right: Vec<_> = eye.iter().copied().filter(|p| p[2] >= eyes[2]).collect();
    let apart = 0.5 * (mean(&right)?[2] - mean(&left)?[2]);
    Some(Place { eyes, mouth, apart })
}

/// `FACE_SHEET_ZOOM=nose|eyes|mouth`: a close look at one place.
fn zoom() -> Option<f32> {
    match std::env::var("FACE_SHEET_ZOOM").ok()?.as_str() {
        "nose" => Some(0.6),
        "eyes" => Some(0.0),
        "mouth" => Some(1.0),
        _ => None,
    }
}

/// Half the height the pictures show, in the figure's units.
fn half_of(at: Place) -> f32 {
    let whole = (1.75 * (at.eyes[1] - at.mouth[1]).abs()).max(2.6 * at.apart);
    whole * if zoom().is_some() { 0.38 } else { 1.0 }
}

/// The paint of the modelled skin against the shipped paint, region by region.
fn regions(a: &View, b: &View, at: Place) -> String {
    let half = half_of(at);
    let cy = 0.6 * at.eyes[1] + 0.4 * at.mouth[1];
    let drop = (at.eyes[1] - at.mouth[1]).max(1e-6);
    let mut sum: std::collections::BTreeMap<&str, (f64, f64, [f64; 3], usize)> = Default::default();
    let lum = |c: [f32; 3]| 0.299 * c[0] + 0.587 * c[1] + 0.114 * c[2];
    for y in 0..SIZE {
        for x in 0..SIZE {
            let o = y * SIZE + x;
            if !a.covered[o] || b.kind[o] != Some(HeadPartKind::Skin) {
                continue;
            }
            let across = (((x as f32 + 0.5) / SIZE as f32 - 0.5) * 2.0 * half / at.apart).abs();
            let up = cy - ((y as f32 + 0.5) / SIZE as f32 - 0.5) * 2.0 * half;
            // 0 at the eyes, 1 at the teeth's middle.
            let down = (at.eyes[1] - up) / drop;
            let name = match down {
                d if d < -0.35 && across < 1.6 => "1 forehead",
                d if d < 0.2 && across < 1.8 && across > 0.35 => "2 eyes",
                d if d < 0.68 && across < 0.45 => "3 nose",
                d if d < 0.7 && (0.45..1.8).contains(&across) => "4 cheeks",
                d if (0.68..0.85).contains(&d) && across < 0.8 => "5 upper lip",
                d if (0.85..1.2).contains(&d) && across < 0.8 => "6 mouth",
                d if (1.2..1.8).contains(&d) && across < 0.8 => "7 chin",
                d if (0.7..1.6).contains(&d) && across < 1.8 => "8 jowls",
                _ => continue,
            };
            let e = sum.entry(name).or_default();
            e.0 += f64::from(lum(a.paint[o]));
            e.1 += f64::from(lum(b.paint[o]));
            for k in 0..3 {
                e.2[k] += f64::from((b.paint[o][k] - a.paint[o][k]).abs());
            }
            e.3 += 1;
        }
    }
    sum.iter()
        .map(|(name, (p, q, d, n))| {
            let mean = d.iter().sum::<f64>() / 3.0 / (*n).max(1) as f64;
            format!("{} {:.2}/{:.3}", &name[2..], q / p.max(1e-9), mean)
        })
        .collect::<Vec<_>>()
        .join(", ")
}

fn save(path: &std::path::Path, rgb: &[u8], w: usize, h: usize) {
    let f = std::fs::File::create(path).unwrap();
    let mut enc = png::Encoder::new(std::io::BufWriter::new(f), w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header().unwrap().write_image_data(rgb).unwrap();
}

fn draw(
    model: &FigureModel,
    head: &FaceHead,
    textures: &[Option<(u32, u32, Vec<u8>)>],
    verts: &[Vertex],
    at: Place,
    yaw: f32,
    interior: f32,
    opaque: bool,
) -> View {
    let half = half_of(at);
    let (sin, cos) = yaw.to_radians().sin_cos();
    // Turned about the head's middle (a third of the picture behind the eyes).
    let pivot = [
        at.eyes[0] - if zoom().is_some() { 0.0 } else { 0.5 * half },
        at.eyes[2],
    ];
    let down = zoom().unwrap_or(0.4);
    let cy = (1.0 - down) * at.eyes[1] + down * at.mouth[1];
    let turn = |p: [f32; 3]| {
        let (x, z) = (p[0] - pivot[0], p[2] - pivot[1]);
        [x * cos - z * sin, p[1], x * sin + z * cos]
    };
    let mut depth = vec![f32::MAX; SIZE * SIZE];
    let mut out = View {
        rgb: vec![40; SIZE * SIZE * 3],
        paint: vec![[0.0; 3]; SIZE * SIZE],
        triangle: vec![0; SIZE * SIZE],
        kind: vec![None; SIZE * SIZE],
        covered: vec![false; SIZE * SIZE],
    };
    let light = [0.83f32, 0.5, 0.25];
    let false_colour = std::env::var_os("FACE_SHEET_KINDS").is_some();
    for s in &model.mesh.submeshes {
        let mat = &model.materials[s.material];
        let kind = head
            .part_materials
            .iter()
            .find(|(m, _)| *m == s.material)
            .map(|(_, k)| *k);
        let tex = mat
            .texture
            .and_then(|t| textures.get(t))
            .and_then(|t| t.as_ref());
        let idx = &model.mesh.indices[s.first_index..s.first_index + s.index_count];
        for (number, t) in idx.as_chunks::<3>().0.iter().enumerate() {
            let v = t.map(|i| verts[i as usize]);
            let q = v.map(|v| turn(v.position));
            let p = q.map(|q| {
                (
                    (q[2] / half * 0.5 + 0.5) * SIZE as f32,
                    ((cy - q[1]) / half * 0.5 + 0.5) * SIZE as f32,
                    -q[0],
                )
            });
            let area =
                (p[1].0 - p[0].0) * (p[2].1 - p[0].1) - (p[2].0 - p[0].0) * (p[1].1 - p[0].1);
            if area.abs() < 1e-9 {
                continue;
            }
            let side = SIZE as f32 - 1.0;
            let lo = |f: fn(&(f32, f32, f32)) -> f32| {
                p.iter().map(f).fold(f32::MAX, f32::min).floor().max(0.0) as i32
            };
            let hi = |f: fn(&(f32, f32, f32)) -> f32| {
                p.iter().map(f).fold(f32::MIN, f32::max).ceil().min(side) as i32
            };
            for y in lo(|q| q.1)..=hi(|q| q.1) {
                for x in lo(|q| q.0)..=hi(|q| q.0) {
                    let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                    let w0 = ((p[1].0 - px) * (p[2].1 - py) - (p[2].0 - px) * (p[1].1 - py)) / area;
                    let w1 = ((p[2].0 - px) * (p[0].1 - py) - (p[0].0 - px) * (p[2].1 - py)) / area;
                    let w = [w0, w1, 1.0 - w0 - w1];
                    if w.iter().any(|w| *w < 0.0) {
                        continue;
                    }
                    let z = w[0] * p[0].2 + w[1] * p[1].2 + w[2] * p[2].2;
                    let o = y as usize * SIZE + x as usize;
                    if z >= depth[o] {
                        continue;
                    }
                    let mix = |f: &dyn Fn(usize) -> f32| (0..3).map(|k| w[k] * f(k)).sum::<f32>();
                    let uv = [0, 1].map(|c| mix(&|k| v[k].uv[c]));
                    let mut c = [0, 1, 2, 3].map(|k| mat.base_color[k]);
                    let mut texture_alpha = 1.0f32;
                    if let Some((tw, th, px)) = tex {
                        // Bilinear, as the graphics card samples a texture: texel centres at
                        // (i + 0.5) / size, wrap repeat.
                        let twf = *tw as f32;
                        let thf = *th as f32;
                        let tx = uv[0].rem_euclid(1.0) * twf - 0.5;
                        let ty = uv[1].rem_euclid(1.0) * thf - 0.5;
                        let x0 = tx.floor();
                        let y0 = ty.floor();
                        let (fx, fy) = (tx - x0, ty - y0);
                        let wrap = |i: i32, n: u32| -> u32 {
                            let m = i % n as i32;
                            if m < 0 {
                                (m + n as i32) as u32
                            } else {
                                m as u32
                            }
                        };
                        let mut col = [0.0f32; 4];
                        for (dy, wy) in [(0i32, 1.0 - fy), (1, fy)] {
                            for (dx, wx) in [(0i32, 1.0 - fx), (1, fx)] {
                                let xx = wrap(x0 as i32 + dx, *tw);
                                let yy = wrap(y0 as i32 + dy, *th);
                                let i = ((yy * tw + xx) * 4) as usize;
                                if let Some(tx) = px.get(i..i + 4) {
                                    for k in 0..4 {
                                        col[k] += wx * wy * f32::from(tx[k]) / 255.0;
                                    }
                                }
                            }
                        }
                        for k in 0..4 {
                            c[k] *= col[k];
                        }
                        texture_alpha = col[3];
                    }
                    if opaque {
                        // Test tool: a ghost is drawn opaque, keeping only the texture's cut-out alpha.
                        c[3] = texture_alpha;
                    }
                    if mat.blend.alpha_tested() && c[3] < 0.5 {
                        continue;
                    }
                    if kind.is_some_and(HeadPartKind::interior) {
                        // The factor is linear light, these are sRGB values.
                        for v in c.iter_mut().take(3) {
                            *v *= interior.powf(1.0 / 2.2);
                        }
                    }
                    depth[o] = z;
                    let n = turn_dir([0, 1, 2].map(|c| mix(&|k| v[k].normal[c])), sin, cos);
                    let nl = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-6);
                    let lambert =
                        ((n[0] * light[0] + n[1] * light[1] + n[2] * light[2]) / nl).max(0.0);
                    if false_colour {
                        c = match kind {
                            // The back of a shipped surface: one looks into the head there.
                            None if n[0] < -0.1 * nl => [1.0, 0.4, 0.0, 1.0],
                            None => [0.2, 0.9 * (0.3 + 0.7 * c[1]), 0.2, 1.0],
                            Some(HeadPartKind::Skin) => [0.8, 0.6, 0.5, 1.0],
                            Some(HeadPartKind::Hair) => [0.2, 0.2, 0.9, 1.0],
                            Some(HeadPartKind::Eye) => [1.0, 1.0, 1.0, 1.0],
                            Some(HeadPartKind::Teeth) => [0.0, 1.0, 1.0, 1.0],
                            Some(HeadPartKind::Mouth) => [1.0, 0.0, 0.0, 1.0],
                            Some(HeadPartKind::Lashes) => [0.0, 0.6, 0.0, 1.0],
                            Some(HeadPartKind::Brows) => [0.9, 0.9, 0.0, 1.0],
                            Some(HeadPartKind::Lid) => [0.6, 0.2, 0.8, 1.0],
                            _ => [1.0, 0.0, 1.0, 1.0],
                        };
                    }
                    for (k, light) in c.iter().take(3).enumerate() {
                        out.rgb[o * 3 + k] =
                            (light * (0.55 + 0.65 * lambert) * 255.0).clamp(0.0, 255.0) as u8;
                    }
                    out.paint[o] = [c[0], c[1], c[2]];
                    out.triangle[o] = (s.first_index / 3 + number) as u32;
                    out.kind[o] = kind;
                    out.covered[o] = true;
                }
            }
        }
    }
    out
}

fn turn_dir(n: [f32; 3], sin: f32, cos: f32) -> [f32; 3] {
    [n[0] * cos - n[2] * sin, n[1], n[0] * sin + n[2] * cos]
}
