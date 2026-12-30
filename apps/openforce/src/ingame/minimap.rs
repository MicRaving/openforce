// SPDX-License-Identifier: GPL-3.0-or-later
//! The minimap and the fog of war behind it.

use super::*;

impl GameUi {
    /// The day and night sight of each race (chunk 2022).
    pub fn set_sight_table(&mut self, table: BTreeMap<u8, (u8, u8)>) {
        self.sight = table;
    }

    /// Where the camera looks and which way, for the minimap's view mark.
    pub fn set_camera_mark(&mut self, mark: Option<sf_ui::CameraMark>) {
        if mark != self.camera {
            self.camera = mark;
        }
    }

    /// The minimap's dots in drawing order (`CUiMinimap` `0x00A2DAF0`, `0x00A2DD20`, `0x00A2CC60`,
    /// `0x00A2D000`): portals, bindstones and monuments, buildings, figures, and the avatar and
    /// heroes last. A dot of another player is kept only on a cell the player sees now
    /// (`0x0089913F`); the seat's own dots always show. Colours: [`sf_ui::minimap`].
    pub(super) fn map_dots(&self, world: &World, hero: u16) -> Vec<MapDot> {
        let portals = self.hud.minimap().map_or(&[][..], |m| m.portals());
        minimap_dots(world, hero, self.fog_seat, portals, &self.plan_marks)
    }

    /// Uncover the whole map (captures, debugging).
    pub fn reveal_all(&mut self, world: &mut World) {
        self.ensure_seat(world, None);
        if let Some(seat) = self.fog_seat {
            world.visibility.reveal_all(seat);
        }
        self.mirror_fog(world);
    }

    /// Mark the cells within `range` of `cell` explored (a script's reveal, scenario fixtures).
    pub fn reveal_around(&mut self, world: &mut World, cell: Cell, range: u16) {
        self.ensure_seat(world, None);
        if let Some(seat) = self.fog_seat {
            let grid = world.grid.clone();
            world.visibility.reveal(seat, &grid, cell, range);
        }
        self.mirror_fog(world);
    }

    /// What the minimap shows, for the scenario probes: the view mark's corners in canvas pixels
    /// (outer quad: near left, near right, far left, far right), the dots the HUD draws by kind
    /// and colour, and how much of the map is explored.
    pub fn minimap_probe(&self, world: &World, hero: u16) -> serde_json::Value {
        use serde_json::json;
        if self.hud.dialog_mode() {
            return serde_json::Value::Null;
        }
        let Some(map) = self.hud.minimap() else {
            return serde_json::Value::Null;
        };
        let (x, y, w, h) = sf_ui::hud::MINIMAP_MAP;
        let canvas = |p: (f32, f32)| json!([x as f32 + p.0 * w as f32, y as f32 + p.1 * h as f32]);
        let mark = self.camera.and_then(|c| map.view_mark(c));
        // The dots the HUD draws: `map_dots` already applies the fog (0x0089913F: another
        // player's dot only on a cell seen now; the seat's own always).
        let drawn: Vec<MapDot> = self.map_dots(world, hero);
        let count = |k: DotKind| drawn.iter().filter(|d| d.kind == k).count();
        let at = |d: &MapDot| {
            let (fx, fy) = map.fraction_of(f32::from(d.cell.0), f32::from(d.cell.1));
            (fx, fy)
        };
        json!({
            "mark": mark.map(|q| json!({
                "outer": q[0].corners.map(canvas),
                "inner": q[1].corners.map(canvas),
                "size": map.mark_size(),
            })),
            "dots": {
                "units": count(DotKind::Unit),
                "buildings": count(DotKind::Building),
                "avatar": count(DotKind::Avatar),
                "hero": count(DotKind::Hero),
                "colours": drawn.iter().map(|d| format!("{:02x}{:02x}{:02x}", d.colour[0], d.colour[1], d.colour[2]))
                    .collect::<std::collections::BTreeSet<_>>(),
                "cells": drawn.iter().map(|d| json!([d.cell.0, d.cell.1])).collect::<Vec<_>>(),
                "avatar_at": drawn.iter().find(|d| d.kind == DotKind::Avatar).map(|d| canvas(at(d))),
            },
            "plan_marks": self.plan_marks.len(),
            "explored": self.fog.as_ref().map_or(0, |f| f.explored_count()),
            "alerts": self.map_alerts().len(),
            "alert_cells": self
                .map_alerts()
                .iter()
                .map(|a| json!([a.cell.0, a.cell.1]))
                .collect::<Vec<_>>(),
            "alert_colours": self
                .map_alerts()
                .iter()
                .map(|a| format!("{:02x}{:02x}{:02x}", a.colour[0], a.colour[1], a.colour[2]))
                .collect::<Vec<_>>(),
            "alert_kinds": self
                .map_alerts()
                .iter()
                .map(|a| a.kind)
                .collect::<Vec<_>>(),
            "alert_ages": self.map_alerts().iter().map(|a| a.age).collect::<Vec<_>>(),
            "side": map.side(),
        })
    }

    /// What the player has seen so far.
    #[allow(dead_code)]
    pub fn fog(&self) -> Option<&FogOfWar> {
        self.fog.as_ref()
    }

    /// The fog a platform dump restored (CAMPAIGN-01-09): the map's view state, kept per map.
    /// `tick` is the tick the dump resumes at, so the first pass runs on the normal cadence.
    pub fn set_fog(&mut self, fog: FogOfWar, _tick: u64) {
        self.fog = Some(fog);
        self.fog_rev += 1;
    }

    /// Make the hero's seat a tracked seat of the world's fog (FOG-01, `sf_game::visibility`),
    /// seeded with the grid a dump restored.
    fn ensure_seat(&mut self, world: &mut World, hero: Option<u16>) {
        let side = world.grid.size();
        if side == 0 {
            return;
        }
        let seat = match (self.fog_seat, hero) {
            (Some(s), _) => s,
            (None, Some(h)) => world.figure(h).map_or(0, |f| f.owner),
            (None, None) => return,
        };
        self.fog_seat = Some(seat);
        if world.visibility.seat(seat).is_none() {
            match self.fog.clone().filter(|f| f.side() == side) {
                Some(f) => world.visibility.set_seat(seat, f),
                None => world.visibility.enable(&[seat], side),
            }
        }
    }

    /// Copy the world's grid for the UI (the minimap and the dump read it) when it changed.
    fn mirror_fog(&mut self, world: &World) {
        let Some(seat) = self.fog_seat else { return };
        let rev = world.visibility.revision();
        if self.fog.is_some() && self.fog_world_rev == rev {
            return;
        }
        self.fog_world_rev = rev;
        if let Some(f) = world.visibility.seat(seat) {
            self.fog = Some(f.clone());
            // Only the minimap shows the fog: its zone repaints (`ZoneKeys`).
            self.fog_rev += 1;
        }
    }

    /// The world runs the fog pass on its own tick; the UI keeps the seat tracked and mirrors.
    /// Also called before the load's warm paint (PERF-01-R27-perf240-1), so the mirror is taken
    /// before that paint instead of on the first frame.
    pub fn update_fog(&mut self, world: &mut World, hero: u16) {
        self.ensure_seat(world, Some(hero));
        self.mirror_fog(world);
    }

    /// Give the HUD the minimap's picture.
    pub fn set_minimap(&mut self, minimap: Option<MinimapView>) {
        // The picture's revision is part of the minimap's key ([`MapKey::picture`], O5-43): a new
        // map picture repaints the zone, not the HUD.
        self.hud.set_minimap(minimap);
    }
}

/// The day and night sight of every race (chunk 2022 `racevalues`), by race id.
pub fn sight_table(db: &sf_data::Database) -> BTreeMap<u8, (u8, u8)> {
    let mut out = BTreeMap::new();
    if let Some(table) = db.table(2022) {
        for r in table.iter() {
            if let (Some(race), Some(day), Some(night)) =
                (r.u8("CreoID"), r.u8("DayVisRange"), r.u8("NightVisRange"))
            {
                out.entry(race).or_insert((day, night));
            }
        }
    }
    out
}

/// The minimap's dots: the composition behind [`GameUi::map_dots`], without the HUD around it
/// (`portals` are the map's portal cells, `plan_marks` the player's waiting build plans).
pub(super) fn minimap_dots(
    world: &World,
    hero: u16,
    fog_seat: Option<u16>,
    portals: &[(u16, u16)],
    plan_marks: &[(u16, u16)],
) -> Vec<MapDot> {
    use sf_game::fog::FogState;
    use sf_game::Standing;
    use sf_ui::minimap as mm;
    let player = world.figure(hero).map_or(0, |f| f.owner);
    // The seat whose fog the minimap shows: the HUD tracks the hero's owner.
    let seat = fog_seat.unwrap_or(player);
    let mut out = Vec::new();
    let dot = |cell: Cell, kind, colour| MapDot {
        cell: (cell.x, cell.y),
        kind,
        colour,
    };
    // Every dot list of the original tests `0x0089913F` per entry before drawing it, in every
    // camera mode: figures `0x00A2D000`, buildings `0x00A2CC60`, objects `0x00A2DAF0` /
    // `0x00A2DD20`. It is true where the cell is seen now (blended lit level `>= 0x40`), with the
    // fog off, or outside the map; the port reads the seat's `Visible` state. The seat's own
    // dots always show: its own cell is always in its sight (owner decision 2026-12-18, FOG-01).
    let mut push = |cell: Cell, kind, colour, own: bool| {
        if own || world.fog_state(seat, cell) == FogState::Visible {
            out.push(dot(cell, kind, colour));
        }
    };
    for &(x, y) in portals {
        push(Cell::new(x, y), DotKind::Building, mm::DOT_PORTAL, false);
    }
    for s in &world.rts.objects.specials {
        push(s.cell, DotKind::Building, mm::DOT_MONUMENT, false);
    }
    for (index, b) in world.buildings.iter() {
        // A ruin in its sink window is no standing building (RTS-01-105): its dot goes at
        // the fall, not at the teardown.
        if world.building_fallen(index) {
            continue;
        }
        // The building's relation race is the runtime record's (chunk `0x0A` `+0xB`,
        // 0x006C6820); the script table keeps only position, owner and type.
        let race = world.rts.records.get(&index).map_or(0, |r| r.race);
        let colour = if player == 0 {
            mm::DOT_NO_PLAYER
        } else if b.owner == player {
            mm::DOT_OWN
        } else {
            mm::dot_colour(
                false,
                world.standing_of_building(player, b.owner, race),
                false,
                false,
            )
        };
        push(b.cell, DotKind::Building, colour, b.owner == player);
    }
    // The player's waiting plans (the global build queue, ours): the own colour dimmed, so a
    // plan reads as a building that is not there yet. They are the player's own marks and stay
    // whatever the fog says (the original has no such dots).
    let plan_colour = mm::DOT_OWN.map(|c| (u16::from(c) * 11 / 20) as u8);
    for &(x, y) in plan_marks {
        push(Cell::new(x, y), DotKind::Building, plan_colour, true);
    }
    let mut heroes = Vec::new();
    for (slot, f) in world.figures() {
        if f.is_free() || f.flags & (figure_flags::DEAD | figure_flags::RESERVED_ONLY) != 0 {
            continue;
        }
        let standing = world.standing_of(player, f);
        // An animal shows only while it is hostile.
        if player != 0 && world.is_animal(f) && standing != Standing::Hostile {
            continue;
        }
        let own = f.owner == player;
        // The hero this session plays is the avatar whatever its job record says.
        let kind = if slot == hero { 10 } else { f.job.task };
        let colour = mm::dot_colour(
            own,
            standing,
            (9..=12).contains(&kind),
            f.flags & figure_flags::IMPORTANT_DIALOG != 0,
        );
        match (own, kind) {
            (true, 10) => heroes.push(dot(f.cell, DotKind::Avatar, colour)),
            (true, 9) => heroes.push(dot(f.cell, DotKind::Hero, colour)),
            _ => push(f.cell, DotKind::Unit, colour, own),
        }
    }
    out.extend(heroes);
    out
}

/// The average colour of every landscape texture the tile table uses, by landscape number.
pub(super) fn ground_colours(art: &sf_render::Art, numbers: &[u8]) -> BTreeMap<u8, [f32; 3]> {
    let mut out = BTreeMap::new();
    for &n in numbers {
        if n == 0 || out.contains_key(&n) {
            continue;
        }
        let Some(tex) = art
            .landscape_texture(u16::from(n))
            .and_then(|p| art.decoded_texture_at(p))
        else {
            continue;
        };
        let Ok(px) = tex.texels() else {
            continue;
        };
        let px = px.as_chunks::<4>().0;
        let step = (px.len() / 4096).max(1);
        let (mut sum, mut count) = ([0f32; 3], 0f32);
        for p in px.iter().step_by(step) {
            for (s, c) in sum.iter_mut().zip(p) {
                *s += f32::from(*c);
            }
            count += 1.0;
        }
        if count > 0.0 {
            out.insert(n, sum.map(|s| s / count));
        }
    }
    out
}

/// The map's picture for the minimap (`CUiMinimap`, `0x00B0A0C0`): the overview chunk (0x35)
/// colours the cells when the map has one, else the ground textures of the tiles do (draft: the
/// original's source for such maps is unread), else the engine's blue. Water, relief, the
/// playable window and the y flip are [`MinimapView`]'s.
pub fn minimap_for(
    world: &World,
    doc: Option<&sf_map::MapDocument>,
    art: Option<&sf_render::Art>,
) -> Option<MinimapView> {
    let side = world.grid.size();
    if side == 0 {
        return None;
    }
    let n = usize::from(side);
    let cells: Vec<Cell> = (0..n * n)
        .map(|i| Cell::new((i % n) as u16, (i / n) as u16))
        .collect();
    let heights: Vec<u16> = cells.iter().map(|c| world.grid.height(*c)).collect();
    let water: Vec<bool> = cells
        .iter()
        .map(|c| world.grid.flags(*c) & sf_game::map::cell_flags::WATER != 0)
        .collect();
    let playable: Vec<bool> = cells
        .iter()
        .map(|c| world.grid.cell(*c).is_some_and(|s| s.tile != 0))
        .collect();
    let mut colour: Option<Vec<[u8; 3]>> = None;
    if let Some(lm) = doc
        .and_then(|d| d.views.lightmap.as_ref())
        .filter(|l| l.width > 0 && l.height > 0)
    {
        let (w, h) = (usize::from(lm.width), usize::from(lm.height));
        colour = Some(
            cells
                .iter()
                .map(|c| {
                    let (tx, ty) = (usize::from(c.x) * w / n, usize::from(c.y) * h / n);
                    let at = (ty * w + tx) * 3;
                    // The raster is a 24-bit D3D surface: its bytes are B, G, R (MAP-01-11).
                    match lm.pixels.get(at..at + 3) {
                        Some([b, g, r]) if (*r, *g, *b) != (0, 0, 0) => [*r, *g, *b],
                        _ => sf_ui::minimap::DEFAULT_COLOUR,
                    }
                })
                .collect(),
        );
    } else if let (Some(art), Some(doc)) = (art, doc) {
        let numbers: Vec<u8> = doc
            .chunks_with(4)
            .into_iter()
            .next()
            .map(|c| c.payload.iter().take(63).copied().collect())
            .unwrap_or_default();
        let grounds = ground_colours(art, &numbers);
        let mut per_tile: Vec<Option<[u8; 3]>> = Vec::with_capacity(256);
        for t in 0..=255u8 {
            let mix = sf_render::terrain_blend::tile_mix(t, &world.grid.tile(t).bytes, &numbers);
            let (mut sum, mut weight) = ([0f32; 3], 0f32);
            for (g, w) in mix {
                // A `D`-variant ground takes the same landscape texture's average as its plain
                // variant (the editor's chunk-less fallback, MAP-01-11); dropping it left those
                // tiles on the engine's blue default - the owner's round-61 "still wrong in the
                // in-game minimap".
                if let sf_render::terrain_blend::Ground::Landscape(n)
                | sf_render::terrain_blend::Ground::LandscapeD(n) = g
                {
                    if let Some(c) = grounds.get(&n) {
                        for (s, v) in sum.iter_mut().zip(c) {
                            *s += v * w;
                        }
                        weight += w;
                    }
                }
            }
            per_tile.push((weight > 0.0).then(|| sum.map(|s| (s / weight) as u8)));
        }
        colour = Some(
            cells
                .iter()
                .map(|c| {
                    let tile = world.grid.cell(*c).map_or(0, |s| s.tile);
                    per_tile
                        .get(usize::from(tile))
                        .copied()
                        .flatten()
                        .unwrap_or(sf_ui::minimap::DEFAULT_COLOUR)
                })
                .collect(),
        );
    }
    let mut view = MinimapView::build(&MinimapInputs {
        side,
        colour: colour.as_deref(),
        heights: &heights,
        water: &water,
        playable: &playable,
    })?;
    view.set_portals(portal_cells(doc));
    Some(view)
}

/// The map's portals (chunk `0x23` and the `0x30A` / `0xB2B` objects of chunk `0x1D`), by cell:
/// the minimap draws them as dots (`0x00A2DD20`).
fn portal_cells(doc: Option<&sf_map::MapDocument>) -> Vec<(u16, u16)> {
    let Some(doc) = doc else {
        return Vec::new();
    };
    let mut cells: std::collections::BTreeSet<(u16, u16)> = doc
        .views
        .portals
        .iter()
        .map(|p| (p.cell.x(), p.cell.y()))
        .collect();
    cells.extend(
        doc.views
            .world_objects
            .iter()
            .filter(|o| matches!(o.object_type, sf_game::objects::PORTAL_OBJECT | 0xB2B))
            .map(|o| (o.id_low, o.id_high)),
    );
    cells.into_iter().collect()
}
