// SPDX-License-Identifier: GPL-3.0-or-later
//! Keeping what is drawn, and what the scripts can see, in step with the sim: the resource
//! deposits (RTS-01-16, RENDER-01-15), the water splashes (RENDER-01-15) and the script host's
//! client state and outputs (SCRIPT-02-05, -06).

use super::*;
use sf_game::effects::kind;
use sf_game::map::cell_flags;
use sf_render::objects::{sync_resources, ObjectLibrary, ResourceSync};
use sf_scriptapi::outputs::ScriptOut;

/// Strength of the splash a spell's impact or a fall makes (`GpuRenderer::splash`: 1 is a spell).
const IMPACT_SPLASH: f32 = 1.0;
/// Strength of the ripple a figure makes stepping into the water.
const STEP_SPLASH: f32 = 0.4;
/// Ticks an info text that asks to clear after its speech stays on screen for the scripts'
/// `IsInfoTextActive` (a text without that flag stays until a script clears it, as in the engine).
const INFO_TEXT_TICKS: u64 = 50;
/// How long one queued info text stays before the next shows. Read: the UI's message queue
/// (entries of 0x34 bytes) shows its first entry and, when the entry names no time, holds it
/// 3000 ms (the default in 0x009E4D90; 0x009F01C0 hides it and takes the next) = 30 ticks of
/// 100 ms. Ours (unread): that `SetInfoText` (0x1FAA) feeds this queue - its UI-side handler was
/// not found - and that its texts take the default time.
const INFO_TEXT_SHOWN_TICKS: u64 = 30;

/// The spacing after an outcry whose script asked for the delay: `Outcry{Delay = TRUE}` (the
/// default, `GdsActions.lua:861`) is "the 3-second delay after an outcry", `Delay = FALSE` turns
/// it off "so that a dialog's outcries play directly one after the other"; 3 s = 30 ticks of
/// 100 ms, the hold the UI's message queue gives an entry that names no time (`INFO_TEXT_SHOWN_TICKS`;
/// the callback of message 0x1FA9, 0x00971FC0, hands the line on with its delay word; the
/// callback body itself was not read).
const OUTCRY_SPACING_TICKS: u64 = INFO_TEXT_SHOWN_TICKS;

/// The outcries waiting to be shown, one at a time: after a line with `delay` the next waits
/// [`OUTCRY_SPACING_TICKS`]; after one without it, the next may follow at once.
#[derive(Debug, Default)]
pub(crate) struct OutcryQueue {
    waiting: std::collections::VecDeque<(String, bool)>,
    free_at: u64,
}

impl OutcryQueue {
    pub(crate) fn push(&mut self, text: String, delay: bool) {
        self.waiting.push_back((text, delay));
    }

    /// The line to show at `tick`, if it is its turn.
    pub(crate) fn next(&mut self, tick: u64) -> Option<String> {
        if tick < self.free_at {
            return None;
        }
        let (text, delay) = self.waiting.pop_front()?;
        self.free_at = if delay {
            tick + OUTCRY_SPACING_TICKS
        } else {
            tick
        };
        Some(text)
    }
}

/// Whether the info text `shown` must be put on the notice row again: it is still the active one
/// (`tick < until`; `u64::MAX` when the script's `SetInfoText` has no `ClearAfterSpeech`, so it
/// stays until the next text replaces or clears it) and the row is free. The row's own life is
/// the HUD's (`NOTICE_TICKS`), never the tip's: the box of the original is a state
/// (`IsInfoTextActive`), not a transient line (U4).
fn info_text_keeps_shown(shown: &str, until: u64, tick: u64, row_empty: bool) -> bool {
    !shown.is_empty() && tick < until && row_empty
}

/// The map's object table at a tick: each object cell's `(kind, angle)`.
type ObjectTable = BTreeMap<Cell, (u16, u16)>;

/// The effect records that mean something hit the ground (or a figure) at a place.
const IMPACTS: [u16; 6] = [
    kind::SPELL_HIT_WORLD,
    kind::SPELL_HIT_TARGET,
    kind::SPELL_MISS_TARGET,
    kind::METEOR_HIT,
    kind::BLIZZARD_HIT,
    kind::STONE_HIT,
];

/// What the per-tick sync keeps between ticks.
#[derive(Default)]
pub(super) struct WorldSync {
    resources: ResourceSync,
    library: Option<ObjectLibrary>,
    /// Whether each figure stood in water after the last tick.
    in_water: BTreeMap<u16, bool>,
    /// The newest effect record already looked at.
    effects_seen: u32,
    /// Splashes since the last frame, renderer space.
    splashes: Vec<(Vec3, f32)>,
    /// Splashes started since the game began.
    splash_total: usize,
    /// A bind-point teleport succeeded since the last tick (the engine's event 0x33,
    /// SCRIPT-02-23): raised by the command's answer, never by a distance.
    teleport_pending: bool,
    // The info text on screen and its queue (the original queues them: 0x009E4D90) live in
    // `World::info_text`, where a save carries them (SAVE-01-T13).
    /// The outcries the scripts called out, waiting their turn (SCRIPT-005).
    outcries: OutcryQueue,
    /// The kinds of script output that have no consumer and were logged already.
    logged: BTreeSet<&'static str>,
    /// The enemies the player's figures spotted on the last tick (UI-01-54): a figure that
    /// leaves and comes back rings the minimap again.
    spotted: BTreeSet<u16>,
    /// Enemy scouts the player has been warned about (UI-01-54): rings again when they lose and
    /// regain the player.
    pub(super) enemy_scouts: BTreeSet<u16>,
    /// Whether a fight was live on the last tick (UI-01-54).
    pub(super) engaged: bool,
    /// The fight music the combat status asks for (UI-01-54, AI-01-16).
    pub(super) combat_music: Option<sf_game::ai::CombatMusic>,
    /// The map-object table's signature after the last tick, with the table itself, so a script's
    /// `ChangeObject` reaches the picture (SCRIPT-02 open item 3; RENDER-01-31).
    objects: Option<(u64, ObjectTable)>,
    /// The standing buildings' and the scene's signature the foliage was last hidden for
    /// (RENDER-01-R26-xgi57-2).
    foliage: Option<u64>,
    /// The chests that have been seen **holding** something (SCRIPT-02-13). A chest's lid opens
    /// when the chest the player opened is emptied; a chest whose table rolled nothing at load was
    /// never seen with loot, so it stays shut (its lid only opens on the open event).
    chest_loot_seen: BTreeSet<u16>,
}

impl Game {
    /// Whether a building kind's body ships a looped movie (RENDER-01-31): the scenario harness
    /// asks it to pick a crane/saw/ramp for its frame proof.
    pub fn building_animated(&self, kind: u8) -> bool {
        self.sync
            .library
            .as_ref()
            .is_some_and(|l| l.building_anim(kind).is_some())
    }
}

impl WorldSync {
    /// The bind-point teleport placed the avatar (the answer of `Command::Teleport`, `0xFF8` ->
    /// `0x00727760`): the scripts' event 0x33 is raised once, at the next script sync
    /// (SCRIPT-02-23). Nothing else raises it: not a script `AvatarTeleport{}` (0x007580B0 sends
    /// no event), not a respawn, not a long step.
    pub(super) fn note_teleport(&mut self) {
        self.teleport_pending = true;
    }

    /// Whether event 0x33 is due this tick (taken once).
    pub(super) fn take_teleport_event(&mut self) -> bool {
        std::mem::take(&mut self.teleport_pending)
    }

    /// Forget that a chest ever held loot: the harness's "rolled nothing at load" state
    /// (SCRIPT-02-13). Its lid then stays shut despite an empty store.
    pub(super) fn forget_chest_loot(&mut self, handle: u16) {
        self.chest_loot_seen.remove(&handle);
    }

    /// Whether a chest's lid opens this tick (SCRIPT-02-13): it was **seen holding loot** and its
    /// store reads empty now. Empty before it was ever seen holding something (a table that rolled
    /// nothing at load) is not an open event; a shut chest with loot is remembered.
    pub(super) fn lid_opens(&mut self, handle: u16, items: Option<&[u16]>) -> bool {
        match items {
            // Emptied after the player saw its loot: the open event, and only once.
            Some([]) => self.chest_loot_seen.remove(&handle),
            Some(_) => {
                self.chest_loot_seen.insert(handle);
                false
            }
            None => false,
        }
    }

    /// The sizes of the sync's collections, for the long-run probe (`OPENFORCE_PROFILE`).
    pub(super) fn probe_sizes(&self) -> Vec<(&'static str, usize)> {
        vec![
            ("sync.in_water", self.in_water.len()),
            ("sync.splashes", self.splashes.len()),
            ("sync.spotted", self.spotted.len()),
            ("sync.enemy_scouts", self.enemy_scouts.len()),
        ]
    }
}

/// The name of a script output's kind, for the one log line it gets when nothing consumes it.
pub(super) fn output_kind(out: &ScriptOut) -> &'static str {
    match out {
        ScriptOut::InfoText { .. } => "InfoText",
        ScriptOut::Log { .. } => "Log",
        ScriptOut::MinimapAlert { .. } => "MinimapAlert",
        ScriptOut::UiSound { .. } => "UiSound",
        ScriptOut::EndGame => "EndGame",
        ScriptOut::Reveal { .. } => "Reveal",
        ScriptOut::BindPoint { .. } => "BindPoint",
        ScriptOut::ChangeObject { .. } => "ChangeObject",
        ScriptOut::SetObject { .. } => "SetObject",
        ScriptOut::SpecialSetObject { .. } => "SpecialSetObject",
        ScriptOut::TransferResource { .. } => "TransferResource",
        ScriptOut::ChangeBuildingOwner { .. } => "ChangeBuildingOwner",
        ScriptOut::BuildingChangeRace { .. } => "BuildingChangeRace",
        ScriptOut::AiChangeGoal { .. } => "AiChangeGoal",
        ScriptOut::AttackWave { .. } => "AttackWave",
        ScriptOut::AnimType { .. } => "AnimType",
    }
}

/// The scripts' window number (`kUi_imEquipment` 0 ... `kUi_imNone` 8) for what the HUD shows
/// (SCRIPT-02-05): the open window's page, the merchant, or none.
fn window_number(ui: Option<&GameUi>) -> u32 {
    ui.map_or(sf_scriptapi::client::WINDOW_NONE, GameUi::interface_mode)
}

impl Game {
    /// Everything the shell keeps in step after a tick.
    pub(super) fn sync_tick(&mut self) {
        self.sync_resource_nodes();
        crate::perf_probe::lap("s_sync_resource_nodes");
        self.sync_splashes();
        crate::perf_probe::lap("s_sync_splashes");
        self.sync_object_nodes();
        crate::perf_probe::lap("s_sync_object_nodes");
        self.sync_foliage_under_buildings();
        self.sync_chest_lids();
        crate::perf_probe::lap("s_sync_chest_lids");
        self.sync_monument_banners();
        crate::perf_probe::lap("s_sync_monument_banners");
        self.sync_rally_flags();
        crate::perf_probe::lap("s_sync_rally_flags");
        self.sync_building_flags();
        crate::perf_probe::lap("s_sync_building_flags");
        self.sync_building_effects();
        crate::perf_probe::lap("s_sync_building_effects");
        self.sync_collapse();
        crate::perf_probe::lap("s_sync_collapse");
        self.sync_script_client();
        crate::perf_probe::lap("s_sync_script_client");
        self.route_script_outputs();
        self.show_next_info_text();
        self.keep_info_text_shown();
        self.show_next_outcry();
        crate::perf_probe::lap("s_route_script_outputs");
        self.sync_alerts();
        crate::perf_probe::lap("s_sync_alerts");
        self.sync_enemy_scouts();
        crate::perf_probe::lap("s_sync_enemy_scouts");
        self.sync_engagement();
        crate::perf_probe::lap("s_sync_engagement");
    }

    /// The drawn scene follows the world's map-object table (SCRIPT-02 open item 3): a script's
    /// `ChangeObject`/`SetObject`/`SpecialSetObject` swaps the object at a cell, and the node
    /// there is replaced with the new kind's — a gate that opens is drawn open, and its own mesh
    /// clip plays from that tick (RENDER-01-31). The table is hashed every tick (no allocation);
    /// only a change rebuilds it and diffs.
    fn sync_object_nodes(&mut self) {
        const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
        let mut signature = FNV_OFFSET;
        for o in self.world.map_objects.iter() {
            let cell = u64::from(o.cell.x) << 32 | u64::from(o.cell.y);
            signature = (signature ^ cell).wrapping_mul(FNV_PRIME);
            let kind = u64::from(o.kind) << 16 | u64::from(o.angle);
            signature = (signature ^ kind).wrapping_mul(FNV_PRIME);
        }
        if self.sync.objects.as_ref().map(|(s, _)| *s) == Some(signature) {
            return;
        }
        let table: ObjectTable = self
            .world
            .map_objects
            .iter()
            .map(|o| (o.cell, (o.kind, o.angle)))
            .collect();
        let previous = self.sync.objects.replace((signature, table.clone()));
        let Some((_, previous)) = previous else {
            return;
        };
        for (cell, (kind, angle)) in &table {
            if previous.get(cell) != Some(&(*kind, *angle)) {
                self.sync_object_node(*cell, Some(*kind), *angle);
            }
        }
        for cell in previous.keys() {
            if !table.contains_key(cell) {
                self.sync_object_node(*cell, None, 0);
            }
        }
    }

    /// Foliage under a building is not drawn (ours, owner 2026-12-11, RENDER-01-R26-xgi57-2): a
    /// decorative plant (`scene::foliage_sway`) whose cell a standing building covers (anchor or
    /// footprint) is hidden, and shown again when the building falls. Only the picture changes;
    /// the world keeps the object. Re-checked only when the buildings or the scene's nodes change.
    fn sync_foliage_under_buildings(&mut self) {
        const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
        const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;
        let standing = || self.world.rts.records.iter().filter(|(_, r)| r.health > 0);
        let mut signature = FNV_OFFSET ^ self.live.scene.nodes.len() as u64;
        for (index, r) in standing() {
            for v in [
                u64::from(*index),
                u64::from(r.cell.x) << 16 | u64::from(r.cell.y),
                u64::from(r.kind) << 16 | u64::from(r.angle),
            ] {
                signature = (signature ^ v).wrapping_mul(FNV_PRIME);
            }
        }
        if self.sync.foliage == Some(signature) {
            return;
        }
        self.sync.foliage = Some(signature);
        let mut covered = std::collections::HashSet::new();
        for (_, r) in standing() {
            covered.insert(r.cell);
            for (dx, dy, _) in self.world.building_cells(r.kind, r.angle) {
                let x = u16::try_from(i32::from(r.cell.x) + dx);
                let y = u16::try_from(i32::from(r.cell.y) + dy);
                if let (Ok(x), Ok(y)) = (x, y) {
                    covered.insert(Cell::new(x, y));
                }
            }
        }
        let scene = &mut self.live.scene;
        for i in 0..scene.nodes.len() {
            let Some(node) = scene.nodes.get(i) else {
                continue;
            };
            let Some((_, cell)) = sf_render::objects::parse_object_label(&node.label) else {
                continue;
            };
            let plant = scene
                .mesh(node.mesh)
                .is_some_and(|m| sf_render::scene::foliage_sway(Some(&m.name), None) > 0.0);
            if !plant {
                continue;
            }
            let show = !covered.contains(&cell);
            if scene.is_visible(i) != show {
                scene.set_visible(i, show);
            }
        }
    }

    /// The drawn scene follows a script's object change (SCRIPT-02-06): the node at `cell` is
    /// hidden or replaced with the new kind's, and the renderer rebuilds for it. `false` when
    /// nothing drew (no art, no node) — the table and the grid hold the change regardless.
    fn sync_object_node(&mut self, cell: Cell, kind: Option<u16>, angle: u16) -> bool {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return false;
        };
        let library = self
            .sync
            .library
            .get_or_insert_with(|| ObjectLibrary::load(art));
        let mut states = Vec::new();
        let changed = sf_render::objects::replace_object(
            &mut self.live.scene,
            &mut self.live.base_transforms,
            art,
            library,
            &self.world,
            cell,
            kind,
            angle,
            &mut states,
        );
        if changed {
            // The cell's state clips go with the old object: a `ChangeObject` to another chest
            // kind plays the **new** kind's lid (round 48).
            self.live.drop_object_state(cell);
            if !states.is_empty() {
                self.live.add_object_states(states);
            }
            self.scene_changed = Some(self.sim_tick());
        }
        changed
    }

    /// A chest whose lid is opening (SCRIPT-02-13): the chest the player opened has been **emptied**
    /// — the scene plays the `_open` clip once. The event is the change, not the state: a chest
    /// whose loot table rolled nothing at load already reads empty and its lid must stay shut (it
    /// was never seen holding loot). The scene keeps the state, so this is a cheap scan of the
    /// chest list per tick; a chest already opening is skipped.
    fn sync_chest_lids(&mut self) {
        let mut opened: Vec<Cell> = Vec::new();
        if let Some(ui) = self.ui.as_ref() {
            for chest in ui.chests() {
                let items = self.world.loot.chest_items(chest.handle);
                if self.sync.lid_opens(chest.handle, items) {
                    opened.push(chest.cell);
                }
            }
        }
        if opened.is_empty() {
            return;
        }
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        for cell in opened {
            if self.live.open_object(art, cell) {
                eprintln!("spellforce: chest lid opens at ({}, {})", cell.x, cell.y);
                // The open lid is the chest's **own** mesh instance, appended to the scene and
                // hung on its node: the renderer draws its own copy of the scene and only picks
                // the node's new mesh up when it is rebuilt. Without this the lid stayed shut
                // until some unrelated change (a cut tree, a placed building) rebuilt the scene
                // (round 48).
                self.scene_changed = Some(self.sim_tick());
            }
        }
    }

    /// A monument claimed after the load gains its banners (RENDER-01-26): the scene gets the
    /// claim effect's two waving skins, and the renderer is rebuilt for the new nodes.
    fn sync_monument_banners(&mut self) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        if self.live.sync_monument_banners(&self.world, art) > 0 {
            self.scene_changed = Some(self.sim_tick());
            eprintln!("spellforce: monument banners added");
        }
    }

    /// The rally flag (RTS-01-43) stands at the exit cell of the selected monument, as the
    /// engine's selection pass draws it (0x007A81D0): it follows a new rally point and goes away
    /// with the selection.
    fn sync_rally_flags(&mut self) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let mut cells: Vec<Cell> = self
            .rts
            .monument
            .and_then(|id| self.world.rts.monuments.get(&id))
            .and_then(|m| m.exit)
            .into_iter()
            .collect();
        // A selected figure shows a flag at every mark of the waypoint list it walks
        // (0x007A81D0's figure branch; `waypoint_flags`). Figures whose chain is over are
        // forgotten.
        for slot in &self.selection {
            let Some(f) = self.world.figure(*slot) else {
                continue;
            };
            let remembered = self.rts.marks.entry(*slot).or_default();
            cells.extend(super::rtsplay::waypoint_flags(f, remembered));
        }
        self.rts.marks.retain(|_, m| !m.is_empty());
        let mut added = self.live.show_rally_flags(&self.world, art, &cells);
        // The rally click's `RallyFade` (0x00A39A40): its flag fades at the clicked cell for
        // the effect's window, then goes (the sim runs 10 ticks a second).
        let now = self.sim_tick();
        let window = (sf_render::live::RALLY_FADE_SECONDS * 10.0) as u64;
        self.rts
            .rally_fades
            .retain(|(_, since)| now.saturating_sub(*since) < window);
        let fading: Vec<Cell> = self.rts.rally_fades.iter().map(|(c, _)| *c).collect();
        added |= self.live.show_rally_fades(&self.world, art, &fading);
        if added {
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The flags the buildings fly (RENDER-01-37): a building completed, taken over, manned or
    /// torn down after the load gains, changes or loses its flag and pennant.
    fn sync_building_flags(&mut self) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let library = self
            .sync
            .library
            .get_or_insert_with(|| ObjectLibrary::load(art));
        if self.live.sync_building_flags(&self.world, art, library) {
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The buildings' effect slots (RENDER-01-37 item 3): a farm gains or loses its animals
    /// with the building; the lights and the smoke ride the effects pass every frame.
    fn sync_building_effects(&mut self) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let library = self
            .sync
            .library
            .get_or_insert_with(|| ObjectLibrary::load(art));
        let added = self.live.sync_building_effects(&self.world, art, library);
        // Where the working figures are drawn (RTS-01-97, O5-25; the drawing only).
        self.live.sync_work_places(&self.world, art, library);
        if added {
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The debris actors of fallen buildings (DESTRUCT-01, render-only): spawned at the
    /// building's fall from the falling window's own kind, cell and angle; the sim never
    /// sees them.
    fn sync_collapse(&mut self) {
        if !sf_render::collapse::pieces() {
            return;
        }
        let spawns: Vec<sf_render::collapse::CollapseSpawn> = self
            .world
            .rts
            .falling
            .keys()
            .filter_map(|id| {
                let r = self.world.rts.records.get(id)?;
                Some(sf_render::collapse::CollapseSpawn {
                    id: *id,
                    kind: r.kind,
                    cell: r.cell,
                    angle: r.angle,
                })
            })
            .collect();
        // Buildings hurt at all (a quarter of the life gone): their debris is made ready now -
        // the cut of the kind's pieces and the pooled mesh cost 10-19 ms in one frame, which
        // would land on the fall of a building killed in a few blows - so the fall shows in
        // the frame it happens.
        // A building the player is asked to destroy (the confirm of the destroy button is up) is
        // made ready too: the sim lets it fall at the OK from any life, and an unarmed one sank
        // for ~0.8 s before its debris appeared (the owner's "sink starts before the
        // destruction").
        let asked = self.rts.destroy_confirm;
        let armed: Vec<sf_render::collapse::CollapseSpawn> = self
            .world
            .rts
            .records
            .iter()
            .filter(|(id, r)| {
                r.health > 0
                    && r.owner != sf_game::buildings::NO_OWNER
                    && r.is_complete()
                    && (asked == Some(**id)
                        || self
                            .world
                            .building_health_percent(**id)
                            .is_some_and(|p| p <= 75))
            })
            .map(|(id, r)| sf_render::collapse::CollapseSpawn {
                id: *id,
                kind: r.kind,
                cell: r.cell,
                angle: r.angle,
            })
            .collect();
        if self.live.collapse.sync(
            &mut self.live.scene,
            &mut self.live.base_transforms,
            &self.world,
            &spawns,
            &armed,
        ) {
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The minimap alert of a script's `SetMinimapAlert` (SCRIPT-02): the `Type` the script passes
    /// is the number itself (`AlertAttack`..`AlertDragica` = `kAttack`..`kEnemySpotted` = 0..3,
    /// but the maps also write 6 and the like), and the ring's colour is the engine's own table of
    /// the ring drawer (0x00A2F7D0, a switch on the type, colour 0xRRGGBB): 0 red, 1 0xA56D00,
    /// 2 white, 3 yellow, 4 and 9 green, 5 0xC8785A, 6 0xDCFFDC, 7 blue, 8 0xD7E1FF, 10 0x009B00,
    /// and any other number white. (The drawer also fades types 2 and 8 differently; the ring's
    /// size and fade here are ours.)
    fn script_alert_colour(kind: u32) -> [u8; 3] {
        let rgb: u32 = match kind {
            0 => 0xFF_0000,
            1 => 0xA5_6D00,
            3 => 0xFF_FF00,
            4 | 9 => 0x00_FF00,
            5 => 0xC8_785A,
            6 => 0xDC_FFDC,
            7 => 0x00_00FF,
            8 => 0xD7_E1FF,
            10 => 0x00_9B00,
            _ => 0xFF_FFFF,
        };
        [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
    }

    /// A player figure that spots an enemy tells the player: the minimap rings the enemy's cell
    /// and `kUiSoundEnemySpotted` (`ui_lookout.wav`, SndTracks.lua) plays. The engine's sight
    /// pass records what every figure saw (`World::ai.sight.seen_by`, 0x007635D3); a figure the
    /// player's side had not seen on the last tick is new.
    fn sync_alerts(&mut self) {
        let player = self.figure(self.hero).map_or(1, |f| f.owner);
        let lookers: Vec<u16> = self
            .world
            .figures()
            .filter(|(_, f)| f.owner == player && !f.has_flag(sf_game::figure::figure_flags::DEAD))
            .map(|(i, _)| i)
            .collect();
        let mut seen: BTreeSet<u16> = BTreeSet::new();
        for looker in lookers {
            for &enemy in self.world.ai.sight.seen_by(looker) {
                seen.insert(enemy);
            }
        }
        let fresh: Vec<Cell> = seen
            .iter()
            .filter(|e| !self.sync.spotted.contains(e))
            .filter_map(|e| self.figure(*e))
            .filter(|f| !f.has_flag(sf_game::figure::figure_flags::DEAD))
            .map(|f| f.cell)
            .collect();
        self.sync.spotted = seen;
        if fresh.is_empty() || self.ui.is_none() {
            return;
        }
        let now = self.sim_tick();
        if let Some(ui) = self.ui.as_mut() {
            for cell in fresh {
                // A player figure's own sighting keeps a neutral ring (ours: the lookout cue and
                // the yellow scout ring belong to the enemy scout's report, sync_enemy_scouts),
                // and the throttle of UI-01-85 drops the sightings that come too soon.
                ui.ping(
                    crate::ingame::PingKind::Sighting,
                    cell,
                    sf_ui::alert_colour::NOTIFY,
                    now,
                );
            }
        }
    }

    /// Cut trees, worked stones and regrown trees change in the live scene (RTS-01-16). The
    /// renderer is rebuilt when a node draws another mesh or a node was added.
    fn sync_resource_nodes(&mut self) {
        let Some((art, _)) = self.figure_art.as_ref() else {
            return;
        };
        let library = self
            .sync
            .library
            .get_or_insert_with(|| ObjectLibrary::load(art));
        let changes = sync_resources(
            &self.world,
            art,
            library,
            &mut self.live.scene,
            &mut self.live.base_transforms,
            &mut self.sync.resources,
        );
        if changes.needs_rebuild() {
            self.scene_changed = Some(self.sim_tick());
        }
    }

    /// The renderer-space point of a cell, on the ground.
    fn splash_point(&self, cell: Cell) -> Vec3 {
        use sf_render::std_camera::CELL_SIZE;
        let (x, y) = (f32::from(cell.x) * CELL_SIZE, f32::from(cell.y) * CELL_SIZE);
        sf_render::to_render(Vec3::new(x, y, self.live.heights.world_height(x, y)))
    }

    fn in_water(&self, cell: Cell) -> bool {
        self.world.grid.cell(cell).is_some() && self.world.grid.flags(cell) & cell_flags::WATER != 0
    }

    /// Splashes for what lands in water: a spell's impact, a projectile's hit or a falling
    /// object's (the sim's effect records), and a figure that steps into water.
    fn sync_splashes(&mut self) {
        let mut found: Vec<(Cell, f32)> = Vec::new();
        let mut newest = self.sync.effects_seen;
        for (key, record) in self.world.visual_effects.iter() {
            if key <= self.sync.effects_seen {
                continue;
            }
            newest = newest.max(key);
            if !IMPACTS.contains(&record.kind) {
                continue;
            }
            let cell = self.world.effect_cell(record.target);
            if let Some(cell) = cell.filter(|c| self.in_water(*c)) {
                found.push((cell, IMPACT_SPLASH));
            }
        }
        self.sync.effects_seen = newest;
        // A figure's first step into water, for the figures near the camera.
        let target = self.camera.target;
        let near = |c: Cell| {
            let (x, y) = (
                f32::from(c.x) * sf_render::std_camera::CELL_SIZE,
                f32::from(c.y) * sf_render::std_camera::CELL_SIZE,
            );
            (x - target[0]).hypot(y - target[1]) <= POSE_RADIUS
        };
        let mut now: BTreeMap<u16, bool> = BTreeMap::new();
        for (slot, figure) in self.figures() {
            if figure.is_free() || figure.has_flag(sf_game::figure::figure_flags::DEAD) {
                continue;
            }
            let wet = self.in_water(figure.cell);
            if wet && self.sync.in_water.get(&slot) == Some(&false) && near(figure.cell) {
                found.push((figure.cell, STEP_SPLASH));
            }
            now.insert(slot, wet);
        }
        self.sync.in_water = now;
        self.sync.splash_total += found.len();
        for (cell, strength) in found {
            let at = self.splash_point(cell);
            self.sync.splashes.push((at, strength));
        }
    }

    /// How many map objects of the live scene are hidden (a tree cut down, a stone used up): what
    /// the scenarios check of [`Game::sync_tick`]'s resource sync.
    pub fn hidden_objects(&self) -> usize {
        self.live
            .scene
            .nodes
            .iter()
            .zip(&self.live.base_transforms)
            .filter(|(node, base)| {
                sf_render::objects::parse_object_label(&node.label).is_some() && base.0[0][0] == 0.0
            })
            .count()
    }

    /// A model figure's drawn pose: its clip, whether a crossfade between clips is running and its
    /// eased heading (what the scenarios check of the animation blending).
    pub fn pose_of(&self, slot: u16) -> Option<(ClipKind, bool, Option<f32>)> {
        let state = self.poses.get(&slot)?;
        Some((state.clip?.0, state.fade.active(), state.yaw))
    }

    /// The drawn clip's time in seconds (the cast chain's continuity, FIG-JOB-T4 rule 8).
    pub fn pose_time(&self, slot: u16) -> Option<f32> {
        self.poses.get(&slot)?.clip.map(|(_, t)| t)
    }

    /// The figure library the drawn clips come from (`recipe.animset`): which `walkcycle` row
    /// applies. `None` when the figure has no model.
    pub fn pose_animset(&self, slot: u16) -> Option<String> {
        let fig = self.live.figures.iter().find(|f| f.index == slot)?;
        let model = self.live.models.get(fig.model?)?;
        Some(model.animset().to_string())
    }

    /// Whether the drawn clip's library plays it looped (RACE-01-39: the elf's sawmill loops,
    /// the human's stretches over the stroke): what a scenario checks of the per-race work
    /// movies. `None` without a drawn clip.
    pub fn pose_clip_looped(&self, slot: u16) -> Option<bool> {
        let kind = self.poses.get(&slot)?.clip?.0;
        let fig = self.live.figures.iter().find(|f| f.index == slot)?;
        let model = self.live.models.get(fig.model?)?;
        Some(model.clip_looped(kind))
    }

    /// The ground one walk cycle of the drawn clip spans, in cells (the figure library's
    /// `walkcycle`, FIG-JOB-T8): what a scenario checks of the walk tempo. `None` unless a walk
    /// clip is playing.
    pub fn pose_walk_cycle(&self, slot: u16) -> Option<f64> {
        use sf_render::figure_anim::ClipKind;
        let kind = self.poses.get(&slot)?.clip?.0;
        if !matches!(
            kind,
            ClipKind::Walk
                | ClipKind::Run
                | ClipKind::Retreat
                | ClipKind::CarryFront
                | ClipKind::CarryShoulder
                | ClipKind::CarryMagic
                | ClipKind::CarryFish
        ) {
            return None;
        }
        let fig = self.live.figures.iter().find(|f| f.index == slot)?;
        let model = self.live.models.get(fig.model?)?;
        // Rounded to the data's two decimals, so a scenario can compare the value it reads
        // with the Lua's (`2.7`, not an f32 widened to f64).
        let cycle = f64::from(model.walk_cycle(kind));
        Some((cycle * 100.0).round() / 100.0)
    }

    /// The monument banners the live scene draws (RENDER-01-26).
    pub fn banner_count(&self) -> usize {
        self.live.banners.len()
    }

    /// Each monument's drawing state, by object id (RENDER-01-26).
    pub fn monument_clips(&self) -> Vec<(u16, &'static str)> {
        self.world
            .rts
            .monuments
            .iter()
            .map(|(id, m)| (*id, sf_render::monument::monument_clip(m).name()))
            .collect()
    }

    /// How many visible building nodes repeat the label of another visible one (`building K at
    /// X,Y`): a building drawn twice depth-fights itself and flickers. Always 0. A repeat is the
    /// same label on the same mesh: the nodes of one flag share a label across their meshes (the
    /// flag, the occupied pennant, the pole), which is no double draw.
    pub fn doubled_buildings(&self) -> usize {
        let mut seen = std::collections::BTreeSet::new();
        self.live
            .scene
            .nodes
            .iter()
            .zip(&self.live.base_transforms)
            .filter(|(node, base)| node.label.starts_with("building ") && base.0[0][0] != 0.0)
            .filter(|(node, _)| !seen.insert((node.label.as_str(), node.mesh)))
            .count()
    }

    /// How many water splashes were started since the game began (the scenarios check it).
    pub fn splashes_started(&self) -> usize {
        self.sync.splash_total
    }

    /// The splashes the next frame starts (renderer space, strength).
    pub(super) fn take_splashes(&mut self) -> Vec<(Vec3, f32)> {
        std::mem::take(&mut self.sync.splashes)
    }

    /// One queued info text at a time: the next shows only once the one on screen has had its
    /// time ([`INFO_TEXT_SHOWN_TICKS`]; 0x009E4D90 / 0x009F01C0).
    fn show_next_info_text(&mut self) {
        let tick = self.sim_tick();
        if tick < self.world.info_text.shown_until {
            return;
        }
        if !self.world.info_text.queue.is_empty() {
            let (tag, text) = self.world.info_text.queue.remove(0);
            self.notice(&text);
            self.world.info_text.shown = text;
            self.world.info_text.shown_tag = tag;
            self.world.info_text.shown_until = tick + INFO_TEXT_SHOWN_TICKS;
        }
    }

    /// Keep the screen's info text up for as long as it is the active one (U4).
    ///
    /// The engine's box lives while the text is active - `IsInfoTextActive` (0x00A51A90) answers
    /// from `CUiGame`'s field `+0x30`, and the tutorial's `GdsStateSystem.lua` says of its flow
    /// that "the last text stays shown until the next one comes" - and a text without
    /// `ClearAfterSpeech` has no end at all: the scripts clear or replace it (n3358's chain). The
    /// HUD's notice row is the only line a tip has here and it empties after `NOTICE_TICKS`, so
    /// the same text is shown again whenever the row is free: an objective tip stays until it is
    /// replaced, and a load shows the text its world carried back (SAVE-01-T13) on the next tick.
    fn keep_info_text_shown(&mut self) {
        let tick = self.sim_tick();
        let row_empty = self
            .ui
            .as_ref()
            .is_some_and(|ui| ui.notice_text().is_none());
        let shown = self.world.info_text.shown.clone();
        let until = self.world.info_text.until;
        if info_text_keeps_shown(&shown, until, tick, row_empty) {
            self.notice(&shown);
        }
    }

    /// Take the scripts' outcries and show the next one whose turn it is (SCRIPT-005): they were
    /// never read before, so no `Outcry{}` line reached the screen.
    fn show_next_outcry(&mut self) {
        if let Some(script) = self.script.as_mut() {
            for o in script.take_outcries() {
                // The line's tag names its text in the chosen language, as a dialog line's and
                // an info text's do; the script's `String` is the German source (SCRIPT-01-50).
                let text = match self.ui.as_ref() {
                    Some(ui) if !o.text.is_empty() => ui.script_text(&o.tag, &o.text),
                    _ => o.text,
                };
                self.sync.outcries.push(text, o.delay);
            }
        }
        let tick = self.sim_tick();
        if let Some(text) = self.sync.outcries.next(tick) {
            self.notice(&text);
        }
    }

    /// What the player's client shows, for the scripts' conditions (SCRIPT-02-05); and the
    /// avatar's teleport (Gd event 0x33).
    fn sync_script_client(&mut self) {
        // The script client's lists are read from the world while the script is held mutably
        // (simcore-r46, PERF-02: the borrow that used to copy them through `self.world` per
        // tick, which the borrow checker forbids once the script is borrowed).
        let world = &self.world;
        let Some(script) = self.script.as_mut() else {
            return;
        };
        // Event 0x33 is the bind-point teleport's own (`0xFF8` -> `0x00727760` raises it after
        // the avatar is placed; SCRIPT-02-23), so it is taken from the command's answer and not
        // from the avatar's cell: a script `AvatarTeleport{}`, a respawn or a long step is not
        // a teleport to the scripts (the p101 companions' `Umspawn` chains wait on it).
        if self.sync.take_teleport_event() {
            script.avatar_teleported();
        }
        let client = script.client_mut();
        client.window = window_number(self.ui.as_ref());
        client.iso_view = !self.camera.third_person;
        client.selected_npcs = self
            .selection
            .iter()
            .filter_map(|slot| {
                if *slot == self.hero {
                    return Some(0);
                }
                world.figure(*slot).map(|f| f.npc_id)
            })
            .collect();
        client.selected_monument = self
            .rts
            .monument
            .and_then(|object| world.rts.monuments.get(&object))
            .map(|m| (m.cell.x, m.cell.y));
        client.selected_building = self
            .rts
            .building
            .and_then(|index| world.rts.records.get(&index))
            .map(|r| u32::from(r.kind));
        client.info_text_active = world.tick < self.world.info_text.until
            || !self.world.info_text.queue.is_empty()
            || world.tick < self.world.info_text.shown_until;
        // The spell memory holds items (`IsSpellMemorized(3211)` is the Berserk item): the shell
        // reads the same memory the spell bar was rebuilt from (SPELL-01-03).
        client.spell_memory = self
            .world
            .spell_memory(HERO_OWNER, 0)
            .iter()
            .filter(|item| **item != 0)
            .map(|item| u32::from(*item))
            .collect();
        // The ability lines running on the avatar: `IsMeleeAbilityActive(152)` asks the Berserk
        // line, which n0.lua turns into the tutorial's flag (SCRIPT-02-05). The world's spell
        // table is the same list the engine's test walks (0x006FE4EA).
        let table = &world.handlers.spell_table;
        let mine: BTreeSet<u16> = table
            .on_figure(self.hero)
            .iter()
            .filter_map(|slot| table.get(*slot))
            .map(|slot| slot.line)
            .collect();
        client.ability_lines = mine.into_iter().map(u32::from).collect();
        // The creo ids of the heroes the player has summoned (`IsCreoActive`).
        let player = world.figure(self.hero).map_or(HERO_OWNER, |f| f.owner);
        client.creos = self
            .world
            .heroes
            .summoned
            .iter()
            .filter(|((owner, _), figure)| {
                *owner == player && world.figure(**figure).is_some_and(|f| !f.is_free())
            })
            .filter_map(|((_, slot), _)| {
                self.world
                    .heroes
                    .records
                    .get(&(player, *slot))
                    .map(|r| u32::from(r.creo))
            })
            .collect();
    }

    /// Hand each script command for the screen, the map objects, the RTS side and the AI to
    /// its consumer (SCRIPT-02-06); a kind nothing consumes yet is logged once.
    fn route_script_outputs(&mut self) {
        let Some(script) = self.script.as_mut() else {
            return;
        };
        for out in script.take_outputs() {
            match out {
                // `SetInfoText{String = ""}` clears the box; a text without `ClearAfterSpeech`
                // stays until a script clears or replaces it, which is what the tutorial's chain
                // reads through `IsInfoTextActive` (SCRIPT-02-05).
                ScriptOut::InfoText {
                    tag,
                    text,
                    clear_after_speech,
                    ..
                } => {
                    // The tip's tag names its text in the chosen language; the script's `String`
                    // is the German source (the tutorial's tips showed German on an English
                    // install). An empty text clears the box and has no tag.
                    let text = match self.ui.as_ref() {
                        Some(ui) if !text.is_empty() => ui.script_text(&tag, &text),
                        _ => text,
                    };
                    let until = if text.is_empty() {
                        0
                    } else if clear_after_speech {
                        self.sim_tick() + INFO_TEXT_TICKS
                    } else {
                        u64::MAX
                    };
                    if text.is_empty() {
                        self.world.info_text = sf_game::InfoText::default();
                        // The box is cleared with the text: the row that showed it goes too.
                        if let Some(ui) = self.ui.as_mut() {
                            ui.set_notice("");
                        }
                    } else {
                        self.world.info_text.queue.push((tag, text));
                    }
                    self.world.info_text.until = until;
                }
                ScriptOut::Log { npc, text } => {
                    eprintln!("spellforce: script log (npc {npc}): {text}");
                }
                // The map objects the scripts changed (SCRIPT-02-06): the drawn node follows the
                // table — a gate the script opened opens in the picture too.
                ScriptOut::ChangeObject {
                    x,
                    y,
                    object,
                    angle,
                    change_angle,
                } => {
                    let angle = if change_angle {
                        angle
                    } else {
                        self.world
                            .map_objects
                            .at(Cell::new(x, y))
                            .map_or(angle, |o| o.angle)
                    };
                    self.sync_object_node(Cell::new(x, y), Some(object), angle);
                }
                ScriptOut::SetObject {
                    x,
                    y,
                    object,
                    angle,
                    delete,
                    ..
                } => {
                    let cell = Cell::new(x, y);
                    let kind = (!delete).then_some(object);
                    self.sync_object_node(cell, kind, angle);
                }
                ScriptOut::SpecialSetObject { objects } => {
                    for (x, y, object, angle) in objects {
                        self.sync_object_node(Cell::new(x, y), Some(object), angle);
                    }
                }
                ScriptOut::MinimapAlert { x, y, kind } => {
                    if let Some(ui) = self.ui.as_mut() {
                        ui.add_map_alert(Cell::new(x, y), Self::script_alert_colour(kind));
                    }
                }
                // `CGdsUISoundEvent` (0x1FCA, SOUND-01-14): a script's `PlaySound{Sound=...}`
                // names a UI event id (the `kUiSound*` block); the id picks the sample the shell
                // plays 2D. This is also how a map places an ambience one-shot (the `object_*`
                // rows), so the cue goes to the UI queue.
                ScriptOut::UiSound { sound, .. } => match sf_sound::ui::UiCue::from_id(sound) {
                    Some(cue) => self.sound_fx.push_ui(cue),
                    None => {
                        if self.sync.logged.insert("UiSoundUnmapped") {
                            eprintln!(
                                "spellforce: note: script UI sound {sound} names no cue (SOUND-01-14)"
                            );
                        }
                    }
                },
                // `CGdsEndGame` (0x1FC0, PLAY-01-12): the campaign's final cutscene is over; the
                // shell plays the slot's extro and returns to the menu.
                ScriptOut::EndGame => self.end_game = true,
                // `CGdsRevealUnExplored` (0x1F9C, FOG-01): the script uncovers the fog around a
                // point (range 0 = the whole map, as ui_link's reveal does).
                ScriptOut::Reveal { x, y, range } => {
                    if let Some(ui) = self.ui.as_mut() {
                        let cell = Cell::new(x, y);
                        if range == 0 {
                            ui.reveal_all(&mut self.world);
                        } else {
                            ui.reveal_around(&mut self.world, cell, range);
                        }
                    }
                }
                // `CGdsAddBindPoint{X,Y}` (0xFFF, CAMPAIGN-01-17): the sim places a bindstone on the
                // nearest free standing cell; no bind point is written until the player claims it.
                ScriptOut::BindPoint { x, y } => {
                    if self.add_bindpoint_at(x, y).is_none() {
                        eprintln!(
                            "spellforce: note: AddBindPoint({x}, {y}) found no standing place"
                        );
                    }
                }
                other => {
                    let name = output_kind(&other);
                    if self.sync.logged.insert(name) {
                        eprintln!(
                            "spellforce: script output {name} has no consumer yet \
                             (logged once): {other:?}"
                        );
                    }
                }
            }
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::effects::EffectAt;

    /// A chest's lid answers the **open event**, not an already-empty store: a chest whose table
    /// rolled nothing at load reads empty from the first tick and must stay shut (SCRIPT-02-13,
    /// item 3); a chest emptied after the player saw its loot opens once.
    #[test]
    fn a_chest_rolled_empty_at_load_keeps_its_lid_shut() {
        let mut sync = WorldSync::default();
        // The load state: empty, never seen holding loot.
        assert!(!sync.lid_opens(7, Some(&[])));
        // A chest with loot is remembered, and stays shut.
        assert!(!sync.lid_opens(8, Some(&[1, 2])));
        // The player empties the remembered chest: that is the open event, once.
        assert!(sync.lid_opens(8, Some(&[])));
        assert!(!sync.lid_opens(8, Some(&[])), "the event happens once");
        // The rolled-empty chest is still shut after many ticks.
        assert!(!sync.lid_opens(7, Some(&[])));
        // No loot row at all (the map has no tables): no event either.
        assert!(!sync.lid_opens(9, None));
    }

    /// SCRIPT-02-23: event 0x33 is the bind-point teleport's own (`0xFF8` -> `0x00727760`), so the
    /// sync raises it from that command's answer and from nothing else. Before, any step of more
    /// than two cells in one tick counted as a teleport: a script `AvatarTeleport{}`, a respawn or a
    /// long step fired the p101 companions' `Umspawn` chains where the original sends nothing.
    #[test]
    fn only_the_bind_point_teleport_raises_event_0x33() {
        let mut sync = WorldSync::default();
        // A long step or a script teleport: no command answer, no event, however far the avatar
        // travelled (the old rule compared the two cells and answered true here).
        assert!(!sync.take_teleport_event());
        // The bind-point travel's answer: exactly one event.
        sync.note_teleport();
        assert!(sync.take_teleport_event());
        assert!(!sync.take_teleport_event(), "the event happens once");
        // Another teleport is another event.
        sync.note_teleport();
        assert!(sync.take_teleport_event());
    }

    /// U4 (pt-tut2): a yellow objective tip vanished after about 8 s although the tutorial's text
    /// flow keeps its last text up until the next one comes. The tip is a state
    /// (`IsInfoTextActive`), not a transient notice: it goes back on the free notice row for as
    /// long as the script has not replaced or cleared it, and never after that.
    #[test]
    fn an_info_text_without_a_clear_stays_on_the_row() {
        // `SetInfoText` without `ClearAfterSpeech`: no end at all.
        let stays = u64::MAX;
        assert!(info_text_keeps_shown(
            "Follow the path south",
            stays,
            30,
            true
        ));
        // Long after the notice's own life it is shown again.
        assert!(info_text_keeps_shown(
            "Follow the path south",
            stays,
            5000,
            true
        ));
        // A notice or an outcry on the row keeps its own time first.
        assert!(!info_text_keeps_shown(
            "Follow the path south",
            stays,
            5000,
            false
        ));
        // A text with `ClearAfterSpeech` ends with its speech (`INFO_TEXT_TICKS`).
        assert!(info_text_keeps_shown("Very good", 1050, 1000, true));
        assert!(!info_text_keeps_shown("Very good", 1050, 1051, true));
        // A cleared text draws nothing.
        assert!(!info_text_keeps_shown("", stays, 5000, true));
    }

    /// The script's alert type is the engine's number (0x00A2F7D0's table), not a text id: the
    /// maps' `Type = 6` rings light green, an attack (0) red, an unknown number white.
    #[test]
    fn a_script_alert_takes_the_engines_colour_for_its_number() {
        assert_eq!(Game::script_alert_colour(0), [255, 0, 0]);
        assert_eq!(Game::script_alert_colour(6), [0xDC, 0xFF, 0xDC]);
        assert_eq!(Game::script_alert_colour(3), [255, 255, 0]);
        assert_eq!(Game::script_alert_colour(99), [255, 255, 255]);
    }

    /// SCRIPT-005: an outcry with `Delay` holds the next one for three seconds; without it the
    /// next follows on the same tick.
    #[test]
    fn an_outcry_with_delay_spaces_the_next_by_three_seconds() {
        let mut q = OutcryQueue::default();
        q.push("a".into(), true);
        q.push("b".into(), true);
        q.push("c".into(), false);
        q.push("d".into(), false);
        assert_eq!(q.next(100).as_deref(), Some("a"));
        assert_eq!(q.next(101), None);
        assert_eq!(q.next(129), None);
        assert_eq!(q.next(130).as_deref(), Some("b"));
        assert_eq!(q.next(131), None);
        assert_eq!(q.next(160).as_deref(), Some("c"));
        // `c` asked for no delay: `d` follows at once.
        assert_eq!(q.next(160).as_deref(), Some("d"));
        assert_eq!(q.next(161), None);
    }

    /// pt-grey F7: the orc attack's outcries (`P63/n0.lua:805`) showed the script's German
    /// `String` on an English install. Their tags have rows in the text table, so the line the
    /// screen takes is the table's text in the chosen language (`ui.script_text`).
    #[test]
    fn the_outcry_tags_of_greyfell_name_their_english_text() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            return;
        };
        let path = std::path::Path::new(&install)
            .join("data")
            .join("GameData.cff");
        let Ok(db) = sf_data::Database::load(&path) else {
            return;
        };
        let texts = sf_ui::TagTexts::from_database(&db, sf_ui::text::LANGUAGE_ENGLISH);
        for (tag, german) in [
            ("outcryGuardGrey002", "Da sind sie!"),
            ("outcryCommGrey001", "Haltet sie von der Stadt fern!"),
        ] {
            let shown = texts.resolve(tag, german);
            println!("{tag}: {shown}");
            assert_ne!(shown, german, "{tag} has an English row");
        }
    }

    #[test]
    fn every_output_kind_has_a_distinct_name() {
        let outs = [
            ScriptOut::EndGame,
            ScriptOut::Reveal {
                x: 0,
                y: 0,
                range: 0,
            },
            ScriptOut::AiChangeGoal { clan: 0, goal: 0 },
        ];
        let names: BTreeSet<_> = outs.iter().map(output_kind).collect();
        assert_eq!(names.len(), outs.len());
    }

    /// A game on flat ground: the hero (figure 1, owner 1) at (32, 32), a walker (figure 2) at
    /// (20, 20), and a pond of one cell at (24, 24).
    fn pond() -> (Game, Cell) {
        let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for (slot, cell) in [(1, Cell::new(32, 32)), (2, Cell::new(20, 20))] {
            let figure = Figure {
                owner: 1,
                cell,
                ..Figure::default()
            };
            world.insert(slot, figure);
        }
        let water = Cell::new(24, 24);
        let flags = world.grid.flags(water) | cell_flags::WATER;
        let (sector, bits) = (world.grid.sector(water), 0);
        assert!(world.grid.set_dynamic(water, flags, sector, bits));
        let live = sf_render::build_live_scene(&world, Some(1)).unwrap();
        (Game::new(world, live, 1, false), water)
    }

    #[test]
    fn an_impact_in_water_splashes_and_one_on_land_does_not() {
        let (mut game, water) = pond();
        game.world_for_script().add_visual_effect(
            kind::STONE_HIT,
            0,
            EffectAt::Nothing,
            EffectAt::Cell(Cell::new(30, 30)),
            10,
        );
        game.step_once();
        assert_eq!(game.splashes_started(), 0, "the stone fell on land");
        game.world_for_script().add_visual_effect(
            kind::METEOR_HIT,
            0,
            EffectAt::Nothing,
            EffectAt::Cell(water),
            10,
        );
        game.step_once();
        assert_eq!(game.splashes_started(), 1);
        game.step_once();
        assert_eq!(game.splashes_started(), 1, "one record, one splash");
        let splashes = game.take_splashes();
        assert_eq!(splashes.len(), 1);
        let at = sf_render::std_camera::CELL_SIZE * 24.0;
        assert!((splashes[0].0.x - at).abs() < 0.01 && (splashes[0].0.z - at).abs() < 0.01);
    }

    #[test]
    fn a_figure_stepping_into_water_splashes_once() {
        let (mut game, water) = pond();
        game.step_once();
        assert_eq!(game.splashes_started(), 0);
        game.world_for_script().figure_mut(2).unwrap().cell = water;
        game.step_once();
        assert_eq!(game.splashes_started(), 1);
        game.step_once();
        assert_eq!(
            game.splashes_started(),
            1,
            "standing in water is not a step"
        );
    }

    /// SCRIPT-02-05: the window number the scripts see is the open window's interface mode —
    /// the equipment page 0, the quest book 4 — and `kUi_imNone` 8 when nothing is open.
    #[test]
    fn the_window_number_is_the_open_panels_interface_mode() {
        use sf_scriptapi::client::{
            WINDOW_CHARINFO, WINDOW_EQUIPMENT, WINDOW_NONE, WINDOW_PLANS, WINDOW_QUESTBOOK,
            WINDOW_RUNEBOARD, WINDOW_SPELLBOOK,
        };
        assert_eq!(crate::ingame::page_mode(None), WINDOW_NONE);
        for (page, mode) in [
            (sf_ui::questbook::Page::Equipment, WINDOW_EQUIPMENT),
            (sf_ui::questbook::Page::Spellbook, WINDOW_SPELLBOOK),
            (sf_ui::questbook::Page::Runeboard, WINDOW_RUNEBOARD),
            (sf_ui::questbook::Page::Plans, WINDOW_PLANS),
            (sf_ui::questbook::Page::Questbook, WINDOW_QUESTBOOK),
            (sf_ui::questbook::Page::CharInfo, WINDOW_CHARINFO),
        ] {
            assert_eq!(crate::ingame::page_mode(Some(page)), mode, "{page:?}");
        }
        // The tutorial's own asks: the quest book 4 and "any window" (`Negated(new(8))`).
        assert_eq!(
            crate::ingame::page_mode(Some(sf_ui::questbook::Page::Questbook)),
            4
        );
        // Without a UI there is no window at all.
        assert_eq!(window_number(None), WINDOW_NONE);
    }
}
