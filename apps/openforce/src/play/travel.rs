// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign's travel surface in the live game (CAMPAIGN-01-12/-14/-17): the bind-point window,
//! the local teleport through the engine's `0xFF8` path and the bindstone `AddBindPoint` spawns.

use super::*;
use sf_game::BINDSTONE_OBJECT;
use sf_ui::TravelRow;

impl Game {
    /// The map name of each platform (table 2052's file), for the bind points the player holds and
    /// the map being played.
    pub fn set_platform_titles(&mut self, tables: &sf_game::CampaignTables) {
        self.platform_titles.clear();
        let platforms: Vec<u32> = self
            .world
            .bind_points
            .iter()
            .map(|p| p.platform)
            .chain(std::iter::once(self.world.platform))
            .collect();
        for platform in platforms {
            if let Some(title) = tables.map_title(platform) {
                self.platform_titles.entry(platform).or_insert(title);
            }
        }
    }

    /// The platforms whose bindstone names the travel window needs: the ones the player holds a
    /// bind point on, and the map being played.
    pub fn bind_platforms(&self) -> Vec<u32> {
        let mut platforms: Vec<u32> = self
            .world
            .bind_points
            .iter()
            .map(|p| p.platform)
            .chain(std::iter::once(self.world.platform))
            .collect();
        platforms.sort_unstable();
        platforms.dedup();
        platforms
    }

    /// Record the named places of a platform's map and their texts (UI-01-72).
    pub fn set_bind_labels(
        &mut self,
        platform: u32,
        labels: sf_game::BindLabels,
        texts: BTreeMap<u16, String>,
    ) {
        self.bind_labels.insert(platform, (labels, texts));
    }

    /// The bindstone's own name (UI-01-72): the text of the first named place of its map within
    /// reach of its cell, else the map's name with the cell (ours, for a stone no place names).
    fn bind_point_label(&self, p: &sf_game::BindPoint) -> String {
        self.bind_labels
            .get(&p.platform)
            .and_then(|(labels, texts)| {
                let id = labels.text_id_at((p.x, p.y))?;
                texts.get(&id).filter(|t| !t.is_empty()).cloned()
            })
            .unwrap_or_else(|| format!("{} ({}, {})", self.platform_title(p.platform), p.x, p.y))
    }

    /// The title the travel window shows for a platform: table 2052's name, else the number.
    fn platform_title(&self, platform: u32) -> String {
        self.platform_titles
            .get(&platform)
            .cloned()
            .unwrap_or_else(|| format!("Map {platform}"))
    }

    /// Fill and open the bind-point window from the player's `DB 0x815` list (CAMPAIGN-01-13/-14):
    /// the rows are in acquisition order, the last entry (the active bind point) marked. A game
    /// with no UI does nothing.
    pub fn open_bind_travel(&mut self) {
        let last = self.world.bind_points.last().copied();
        let rows: Vec<TravelRow> = self
            .world
            .bind_points
            .iter()
            .map(|p| TravelRow {
                platform: p.platform,
                x: p.x,
                y: p.y,
                label: self.bind_point_label(p),
                active: Some(*p) == last,
            })
            .collect();
        if let Some(ui) = self.ui.as_mut() {
            ui.open_travel(rows);
        }
    }

    /// Travel to a bind point (command `0x1FBA`, CAMPAIGN-01-14): the entry must be in the
    /// player's list; on the same platform the avatar teleports (the `0xFF8` path, event 0x33),
    /// otherwise the request goes to the shell as a map change.
    pub fn travel_to_bind_point(&mut self, platform: u32, x: u16, y: u16) {
        let point = sf_game::BindPoint { platform, x, y };
        if !self.world.bind_points.contains(&point) {
            self.notice("That bind point is not in the player's list");
            return;
        }
        if let Some(ui) = self.ui.as_mut() {
            ui.close_travel();
        }
        if platform == self.world.platform {
            let player = self.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
            // The teleport is a command; the landing cell comes back with the answers (the
            // window puts the drawn figure on it then).
            self.queue(sf_game::Command::Teleport {
                player,
                to: point.cell(),
            });
        } else {
            self.bind_travel = Some(point);
        }
    }

    /// The scenario fixture of a local teleport: the avatar's own command (`0xFF8`), the one the
    /// bind-point travel queues, so the scripts' event 0x33 is raised from its real source
    /// (SCRIPT-02-23); a fixture that only moves the hero raises nothing.
    pub fn teleport_avatar(&mut self, to: Cell) {
        let player = self.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
        self.queue(sf_game::Command::Teleport { player, to });
    }

    /// The cross-map bind-point request the shell acts on, once (CAMPAIGN-01-14).
    pub fn take_bind_travel(&mut self) -> Option<sf_game::BindPoint> {
        self.bind_travel.take()
    }

    /// Give the dev menu the maps it may travel to: the campaign platforms whose `.map` the
    /// install has, with their readable names (J2 item 5).
    pub fn set_dev_maps(&mut self, maps: Vec<(u32, String)>) {
        self.dev_maps = maps;
    }

    /// The dev menu's travel request, once (J2 item 6): the shell resolves the platform's map and
    /// puts the avatar on the map's first start point.
    pub fn take_dev_travel(&mut self) -> Option<u32> {
        self.dev_travel.take()
    }

    /// The script's `AddBindPoint{X,Y}` (CAMPAIGN-01-17): a bindstone at exactly (x, y) when its
    /// footprint is free (CAMPAIGN-01-17, F7) and its node in the live scene. Returns the object and its cell.
    pub fn add_bindpoint_at(&mut self, x: u16, y: u16) -> Option<(u16, Cell)> {
        // The bindstone is a command; the window draws its node with the answer.
        self.queue(sf_game::Command::SpawnBindstone {
            at: Cell::new(x, y),
        });
        Some((0, Cell::new(x, y)))
    }

    /// Put a runtime bindstone's node into the scene (the map's own specials came with the
    /// scene; this one was created after it).
    pub(super) fn draw_bindstone(&mut self, cell: Cell) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let library = sf_render::objects::ObjectLibrary::load(art);
        let before = self.live.scene.nodes.len();
        let mut cache = sf_render::objects::DrawableCache::default();
        // Its contact shadow joins the ground's own patches; the call used to replace them
        // (placestutter20).
        sf_render::objects::add_objects_adding_contact(
            &self.world,
            art,
            &library,
            &[sf_render::objects::Placement {
                kind: sf_render::objects::PlacedKind::Object(BINDSTONE_OBJECT),
                cell,
                angle: 0,
                adorn: None,
            }],
            &mut self.live.scene,
            &mut self.live.base_transforms,
            &mut cache,
        );
        if self.live.scene.nodes.len() > before {
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The bindstone specials of the live map (the probes read them): `(object, cell)` in object
    /// order.
    pub fn bindstones(&self) -> Vec<(u16, Cell)> {
        let mut out: Vec<(u16, Cell)> = self
            .world
            .rts
            .objects
            .specials
            .iter()
            .filter(|s| s.kind == BINDSTONE_OBJECT)
            .map(|s| (s.id, s.cell))
            .collect();
        out.sort_unstable();
        out
    }
}
