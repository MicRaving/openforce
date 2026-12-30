// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign's travel surface in the live game (CAMPAIGN-01-12/-14/-17): the bind-point window,
//! the local teleport through the engine's `0xFF8` path and the bindstone `AddBindPoint` spawns.

use super::*;
use sf_game::BINDSTONE_OBJECT;
use sf_ui::TravelRow;

/// A map the player knows: the map file's words and the text id of its translated name.
pub(crate) struct KnownMap {
    title: String,
    name_id: Option<u16>,
}

impl Game {
    /// The maps the quest book and the travel window may name (ours, HINTS-01-04): those the
    /// campaign has visited, those with a bind point and the one being played.
    pub fn set_known_maps(
        &mut self,
        tables: &sf_game::CampaignTables,
        database: Option<std::sync::Arc<sf_data::Database>>,
        visited: impl IntoIterator<Item = u32>,
    ) {
        let english = |id| {
            database
                .as_ref()
                .and_then(|db| db.text(id, sf_data::language::ENGLISH))
        };
        self.known_maps = visited
            .into_iter()
            .chain(self.bind_platforms())
            .filter_map(|p| {
                let known = KnownMap {
                    title: tables.map_title(p)?,
                    name_id: tables.portal_name_id(p, english),
                };
                Some((p, known))
            })
            .collect();
        self.map_texts = database;
        self.quest_maps = None;
    }

    /// The shell's background read of the quest scripts (HINTS-01-04).
    pub(crate) fn set_quest_scan(&mut self, scan: sf_scriptapi::questmaps::Solved) {
        self.quest_scan = Some(scan);
        self.quest_maps = None;
    }

    /// Whether the background read is done (for the scenario probes).
    pub(crate) fn quest_maps_ready(&self) -> bool {
        self.quest_scan.as_ref().is_some_and(|s| s.get().is_some())
    }

    /// A known map's name in the text language: in English the map file's own words, else the
    /// portal that names it, else the English words.
    fn known_name(&self, known: &KnownMap, language: u8) -> String {
        known
            .name_id
            .filter(|_| language != sf_data::language::ENGLISH)
            .and_then(|id| self.map_texts.as_ref()?.text(id, language))
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| known.title.clone())
    }

    /// Where the next step of each quest is (HINTS-01-04); `None` with the extra hints off and
    /// while the scripts are still being read.
    pub(crate) fn quest_maps(&mut self) -> Option<std::sync::Arc<sf_ui::quest_maps::QuestMaps>> {
        if !self.extra_hints() {
            return None;
        }
        let language = sf_data::language::text_language();
        if !self.quest_maps.as_ref().is_some_and(|m| m.0 == language) {
            let solve = std::sync::Arc::clone(self.quest_scan.as_ref()?.get()?);
            let maps = sf_ui::quest_maps::QuestMaps {
                solve,
                known: self
                    .known_maps
                    .iter()
                    .map(|(p, k)| (*p, self.known_name(k, language)))
                    .collect(),
                current: self.world.platform,
            };
            self.quest_maps = Some((language, std::sync::Arc::new(maps)));
        }
        self.quest_maps.as_ref().map(|m| m.1.clone())
    }

    /// The maps of the next step of the quest last chosen in the quest book.
    pub(crate) fn quest_marks(&mut self) -> std::collections::BTreeSet<u32> {
        match (self.quest_maps(), self.ui.as_ref()) {
            (Some(maps), Some(ui)) => ui
                .quest_chosen()
                .map(|q| maps.next(ui.questbook(), q))
                .unwrap_or_default(),
            _ => Default::default(),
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

    /// The bind point's row label (0x00A54950, UI-01-377): the text of the first named place of
    /// its map within reach of its cell (0x009E70D0, UI-01-72); no place, or a place whose text id
    /// is 0, reads `<unknown>`.
    fn bind_point_label(&self, p: &sf_game::BindPoint) -> String {
        match self.bind_labels.get(&p.platform) {
            Some((labels, texts)) => {
                let id = labels.text_id_at((p.x, p.y));
                let text = id.and_then(|id| texts.get(&id)).map(String::as_str);
                sf_ui::travel::bind_row_label(id, text)
            }
            None => sf_ui::travel::bind_row_label(None, None),
        }
    }

    /// Fill and open the bind-point window from the player's `DB 0x815` list (CAMPAIGN-01-13/-14):
    /// the rows are in acquisition order, the active bind point (its own field, not the last
    /// entry) marked; the row at the clicked bindstone's own cell is dropped (0x00A54950). A
    /// game with no UI does nothing.
    pub fn open_bind_travel(&mut self) {
        let active = self.world.active_bind_point();
        // The maps of the quest last chosen in the quest book (HINTS-01-04).
        let marked = self.quest_marks();
        // The clicked bindstone's cell: the original passes the monument's special-object index
        // (+0xE430) to the window and compares the record's +2/+4 with each row's x and y.
        let here = self
            .rts
            .monument
            .and_then(|object| self.world.rts.monuments.get(&object))
            .map(|m| (m.cell.x, m.cell.y));
        let rows: Vec<TravelRow> = self
            .world
            .bind_points
            .iter()
            .filter(|p| sf_ui::travel::row_shown((p.x, p.y), here))
            .map(|p| TravelRow {
                platform: p.platform,
                x: p.x,
                y: p.y,
                label: self.bind_point_label(p),
                active: Some(*p) == active,
                quest: marked.contains(&p.platform),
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
        if self.world.is_this_map(platform) {
            let player = self.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
            // The teleport is a command; the landing cell comes back with the answers (the
            // window puts the drawn figure on it then).
            self.queue(sf_game::Command::Teleport {
                player,
                to: point.cell(),
            });
        } else if !self.in_session() {
            // A session's peers share one map: a journey is a single player's alone (MP-01-17).
            // A journey to another map makes its point the active one (0x0062C140 calls DB
            // vt+0x19C before the map change); the teleport on the same map does not.
            let player = self.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
            self.world.set_active_bind_point_for(player, point);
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
